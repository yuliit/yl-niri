//! Linux 下的真实 Wayland 客户端。
//!
//! 只做四件事：连接合成器并收集全局对象、建 layer-shell 表面、把预乘
//! ARGB8888 位图经 `wl_shm` 上传、把输入事件翻译成 [`Event`]。
//!
//! 刻意不做的事：不做 DPI 缓冲区缩放（`set_buffer_scale` 保持 1），因为上层
//! 组件拿到的 `Configured` 尺寸就是逻辑尺寸，按 1:1 绘制最不容易出错；真正
//! 需要 HiDPI 时再把缩放因子沿事件链传下去。

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, RawFd};
use std::time::{Duration, Instant};

use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer,
    wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1, ext_idle_notifier_v1,
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1, ext_session_lock_surface_v1,
    ext_session_lock_v1,
};
use wayland_protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1, ext_workspace_handle_v1,
    ext_workspace_manager_v1,
};
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::{
    zwp_keyboard_shortcuts_inhibit_manager_v1,
    zwp_keyboard_shortcuts_inhibitor_v1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface, xdg_toplevel, xdg_wm_base,
};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1, zwlr_gamma_control_v1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1, zwlr_layer_surface_v1,
};

use crate::types::{
    Anchors, CursorRect, Error, Event, InputEvent, Keyboard, Layer,
    LayerOptions, OutputInfo, PointerButton, ResizeEdges, SurfaceId,
    TextInputEvent, WindowOptions, WorkspaceInfo,
};

/// 每个表面维护的共享内存槽：一个 memfd + 两个可轮换的 buffer。
struct ShmSlot {
    file: File,
    /// memfd 的 `MAP_SHARED` 映射，两格首尾相接。
    ///
    /// 增量提交直接往这里画，省掉调用方那份整帧预乘镜像（每窗口 6 MB），
    /// 也省掉每帧 `lseek` + `write` 的系统调用：合成器看到的就是同一片
    /// 页缓存，写完即生效，不需要额外的 flush。
    map: *mut u8,
    map_len: usize,
    pool: wl_shm_pool::WlShmPool,
    buffers: Vec<wl_buffer::WlBuffer>,
    width: u32,
    height: u32,
    stride: usize,
    next: usize,
    /// 两个 buffer 里是否都已经写过一整帧。
    ///
    /// 新建的槽是 memfd 里的一片零，只有被写过的那一格才有内容。锁表面是
    /// 带 alpha 的 ARGB，零就是「全透明」：第一次增量提交若 attach 到还空着
    /// 的那一格，脏区之外全是透明像素，合成器会直接透出桌面壁纸 —— 表现就是
    /// 锁屏后第一次翻页闪一下桌面。
    both_filled: bool,
}

impl ShmSlot {
    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<State>,
        width: u32,
        height: u32,
    ) -> Result<Self, Error> {
        let stride = width as usize * 4;
        let frame = stride * height as usize;
        let total = frame * 2;
        let file = create_memfd("yl-shm", total)?;
        let map = map_shared(&file, total)?;
        let pool = shm.create_pool(file.as_fd(), total as i32, qh, ());
        let mut buffers = Vec::with_capacity(2);
        for index in 0..2 {
            let offset = (index * frame) as i32;
            buffers.push(pool.create_buffer(
                offset,
                width as i32,
                height as i32,
                stride as i32,
                wl_shm::Format::Argb8888,
                qh,
                (),
            ));
        }
        Ok(Self {
            file,
            map,
            map_len: total,
            pool,
            buffers,
            width,
            height,
            stride,
            next: 0,
            both_filled: false,
        })
    }

    /// 两格 buffer 的写时映射。
    fn mapped_mut(&mut self) -> &mut [u8] {
        // SAFETY: `map` 是 `ShmSlot::new` 里 mmap 出来、长度 `map_len` 的
        // `MAP_SHARED` 映射，只在 `&mut self` 下解引用，不会与其它借用重叠。
        unsafe { std::slice::from_raw_parts_mut(self.map, self.map_len) }
    }

    /// 直接在共享内存里画这一帧，返回 `(落在哪一格, 是否整帧重画)`。
    ///
    /// `paint` 对每一格各调用一次，拿到该格的整帧映射、行距，以及「这一格
    /// 是否必须整帧重画」。两格都要写：合成器可能还拿着上一格没释放，轮到
    /// 它时脏区必须已经是新内容，否则翻页会闪回两帧前的旧画面。
    ///
    /// 整帧重画时调用方必须把 damage 也放大到整屏：合成器只重新合成声明过
    /// 的区域，其余部分仍用旧 buffer 的缓存纹理，画面就会前后对不上。
    fn paint_direct(
        &mut self,
        paint: &mut impl FnMut(&mut [u8], usize, bool),
    ) -> Result<(usize, bool), Error> {
        let frame = self.stride * self.height as usize;
        let full = !self.both_filled;
        let index = self.next;
        self.next = (self.next + 1) % self.buffers.len();
        let stride = self.stride;
        let count = self.buffers.len();
        let map = self.mapped_mut();
        for slot in 0..count {
            let dst = &mut map[slot * frame..(slot + 1) * frame];
            paint(dst, stride, full);
        }
        self.both_filled = true;
        Ok((index, full))
    }

    /// 写入一帧像素，返回该帧落在哪个 buffer 上。
    fn write_frame(&mut self, pixels: &[u8]) -> Result<usize, Error> {
        let frame = self.stride * self.height as usize;
        if pixels.len() < frame {
            return Err(Error::Io(format!(
                "像素缓冲不足：需要 {frame} 字节，实际 {}",
                pixels.len()
            )));
        }
        let index = self.next;
        self.next = (self.next + 1) % self.buffers.len();
        let slice = &pixels[..frame];
        self.write_at(index, slice)?;
        if !self.both_filled {
            // 另一格若一直是零，下一次增量提交 attach 上去就是一张全透明的
            // 图，桌面会透出来闪一下，所以第一次就把每一格都填满。
            for slot in 0..self.buffers.len() {
                if slot != index {
                    self.write_at(slot, slice)?;
                }
            }
            self.both_filled = true;
        }
        Ok(index)
    }

    /// 把一整帧写进第 `slot` 格。
    fn write_at(&mut self, slot: usize, slice: &[u8]) -> Result<(), Error> {
        let frame = self.stride * self.height as usize;
        self.file
            .seek(SeekFrom::Start((slot * frame) as u64))
            .map_err(io_err)?;
        self.file.write_all(slice).map_err(io_err)
    }

    /// 只把 `area` 覆盖的行写进共享内存，返回这一帧落在哪个 buffer 上，
    /// 以及是否退回了整帧写入。
    ///
    /// 锁屏静止时每帧只有一张卡片在变，整帧 13MB 的写入纯属白烧 IO。这里
    /// 按行只搬脏区，其余字节保持上一次写入的内容。
    ///
    /// 两个 buffer 都必须更新：合成器可能还拿着上一个 buffer 没释放，轮到
    /// 它时脏区必须已经是新内容，否则翻页会闪回两帧前的旧画面。
    fn write_damage(
        &mut self,
        pixels: &[u8],
        area: (i32, i32, i32, i32),
    ) -> Result<(usize, bool), Error> {
        let frame = self.stride * self.height as usize;
        if pixels.len() < frame {
            return Err(Error::Io(format!(
                "像素缓冲不足：需要 {frame} 字节，实际 {}",
                pixels.len()
            )));
        }
        let (x, y, w, h) = area;
        if w <= 0 || h <= 0 {
            return Ok((self.next, false));
        }
        // 还没写过一整帧时脏区之外都是零，增量提交等于贴一张全透明的图。
        // 这一帧按整帧处理，顺便把每一格都填上。
        if !self.both_filled {
            return Ok((self.write_frame(pixels)?, true));
        }
        let index = self.next;
        self.next = (self.next + 1) % self.buffers.len();
        let width = self.width as usize;
        let x = x as usize;
        let y = y as usize;
        let w = w as usize;
        let h = h as usize;

        // 脏区横跨整行时两块内存都连续，一次写完整块；否则逐行搬。
        let (from, len, row_start) = if x == 0 && w == width {
            (y * width * 4, h * self.stride, y)
        } else {
            (0, 0, y)
        };
        for slot in 0..self.buffers.len() {
            let base = slot * frame;
            if len > 0 {
                let to = (base + row_start * self.stride) as u64;
                self.file.seek(SeekFrom::Start(to)).map_err(io_err)?;
                self.file
                    .write_all(&pixels[from..from + len])
                    .map_err(io_err)?;
                continue;
            }
            let bytes = w * 4;
            for row in y..y + h {
                let from = (row * width + x) * 4;
                let to = (base + row * self.stride + x * 4) as u64;
                self.file.seek(SeekFrom::Start(to)).map_err(io_err)?;
                self.file
                    .write_all(&pixels[from..from + bytes])
                    .map_err(io_err)?;
            }
        }
        Ok((index, false))
    }

    fn buffer(&self, index: usize) -> wl_buffer::WlBuffer {
        self.buffers[index].clone()
    }
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        for buffer in &self.buffers {
            buffer.destroy();
        }
        self.pool.destroy();
        // 映射必须在 wl 对象之后拆：合成器那边可能还拿着这两格在做合成。
        // SAFETY: `map` 来自 `map_shared`，长度为 `map_len`，只在这里释放一次。
        unsafe {
            libc::munmap(self.map as *mut libc::c_void, self.map_len);
        }
    }
}

fn io_err(source: std::io::Error) -> Error {
    Error::Io(source.to_string())
}

/// 把 memfd 映射成可读写的共享内存，返回首地址。
///
/// `wl_shm` 池本来就是 memfd，合成器与客户端共享同一片页缓存；映射之后
/// 客户端可以直接往像素里画，不必再 `lseek` + `write` 搬一遍。
fn map_shared(file: &File, len: usize) -> Result<*mut u8, Error> {
    if len == 0 {
        return Err(Error::Io("共享内存长度为 0".to_string()));
    }
    // SAFETY: `file` 是本进程持有的 memfd，`len` 不超过它的大小（由调用方
    // 用同一算式算出来），映射为 MAP_SHARED 后与池的 fd 指向同一片内存。
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(Error::Io(format!(
            "映射共享内存失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(ptr as *mut u8)
}

fn create_memfd(name: &str, size: usize) -> Result<File, Error> {
    let mut bytes = Vec::with_capacity(name.len() + 1);
    bytes.extend(name.as_bytes());
    bytes.push(0);
    let fd = unsafe {
        libc::memfd_create(
            bytes.as_ptr() as *const libc::c_char,
            libc::MFD_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(Error::Io(format!(
            "memfd_create 失败：{}",
            std::io::Error::last_os_error()
        )));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size as u64).map_err(io_err)?;
    Ok(file)
}

/// 表面的角色。同一个 `SurfaceId` 可能是 layer 表面、锁屏表面或普通窗口，
/// 三者共享共享内存与提交路径，只在销毁时走不同分支。
enum SurfaceRole {
    Layer(zwlr_layer_surface_v1::ZwlrLayerSurfaceV1),
    Lock(ext_session_lock_surface_v1::ExtSessionLockSurfaceV1),
    /// 普通窗口：`xdg_surface` 是角色容器，`xdg_toplevel` 是具体角色。
    /// 销毁顺序必须是 toplevel → xdg_surface → wl_surface。
    Window {
        xdg: xdg_surface::XdgSurface,
        toplevel: xdg_toplevel::XdgToplevel,
    },
}

/// 一个表面及其共享内存。
struct SurfaceEntry {
    surface: wl_surface::WlSurface,
    role: SurfaceRole,
    width: u32,
    height: u32,
    shm: Option<ShmSlot>,
    /// 已登记、尚未触发的 frame 回调。
    ///
    /// 合成器在把上一帧显示出去之后才会触发它，因此这一格在「已提交但还没
    /// 上屏」期间非空：此时再登记只会让回调排成一队，动画反而越画越滞后。
    frame: Option<wl_callback::WlCallback>,
}

/// 一个 output 及其最近一次上报的尺寸。
struct OutputEntry {
    wl: wl_output::WlOutput,
    info: OutputInfo,
}

/// 一个 seat 及其指针/键盘。
#[derive(Default)]
struct SeatEntry {
    /// 只为延长 seat 生命周期而持有；一旦丢弃，合成器会销毁该 seat 对象。
    #[allow(dead_code)]
    wl: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
}

/// 一个 seat 上挂着的一个文本输入对象（`zwp_text_input_v3`）。
///
/// 协议把「这一批输入结果发给谁」交给合成器决定（`enter`），应用这边则
/// 只能说明「我要在哪个表面里输入」（`enable`）。两边都要记：合成器回的
/// `enter` 可能晚于 `enable` 到达，只认其中一边就会丢事件。
struct TextInputEntry {
    input: zwp_text_input_v3::ZwpTextInputV3,
    /// 本端请求激活的表面。
    enabled: Option<SurfaceId>,
    /// 合成器回的 `enter` 指向的表面。
    entered: Option<SurfaceId>,
    /// 一批事件里的预编辑串（`None` 表示这一批没提到它）。
    ///
    /// 第二个元素是输入法给的插入点（协议 `cursor_end`，按字节）：光标报成
    /// `cursor_begin..cursor_end` 一段区间，两端相等才是插入点，应用只认末端。
    preedit: Option<(String, i32)>,
    /// 一批事件里的上屏内容。
    commit: Option<String>,
    /// 一批事件里的删除量。
    delete: Option<(u32, u32)>,
}

/// 一次会话锁：锁对象 + 每个 output 对应的锁表面。
struct LockEntry {
    lock: ext_session_lock_v1::ExtSessionLockV1,
    /// output 下标与锁表面的对应关系。
    surfaces: Vec<(usize, SurfaceId)>,
    /// 是否已收到 `locked`；决定销毁时用 `unlock_and_destroy` 还是 `destroy`。
    locked: bool,
}

/// 一个 seat 上针对某个阈值的空闲通知。
///
/// 记下 seat 下标与阈值是为了重建时能去重：`wl_seat` 与 `ext_idle_notifier_v1`
/// 两个全局对象到达顺序不确定，两边都可能触发一次补建。
struct IdleWatch {
    seat: usize,
    seconds: u32,
    notification: ext_idle_notification_v1::ExtIdleNotificationV1,
}

/// 一个 output 的 gamma 控制对象。
///
/// ramp 长度由合成器在 `gamma_size` 事件里下发，对象刚建好时还是 0；写表前
/// 若仍为 0 说明事件还没派发，需要先同步一轮。
struct GammaEntry {
    output: usize,
    control: zwlr_gamma_control_v1::ZwlrGammaControlV1,
    size: u32,
    /// 合成器回过 `failed`：这块屏拿不到 gamma 调色（虚拟输出、驱动不支持
    /// 都算）。标记后不再重建控制对象，否则每次调色都会换来一串新的失败。
    failed: bool,
}

/// 一个工作区对象及其累积信息。
///
/// 协议把每个字段单独发事件，且允许多次重发（状态变化时只重发 `state`），
/// 因此这里一直持有对象，等 `done` 到来才把整份信息交出去。
struct WorkspaceEntry {
    handle: ext_workspace_handle_v1::ExtWorkspaceHandleV1,
    info: WorkspaceInfo,
    removed: bool,
    /// 合成器是否真的下发过坐标。
    ///
    /// 只有没给坐标时才会退回「序号名」排序，否则两者会互相覆盖。
    has_coords: bool,
}

/// 客户端内部状态。所有 `Dispatch` 实现都写在这里。
struct State {
    /// 只为保持 registry 监听有效而持有。
    #[allow(dead_code)]
    registry: Option<wl_registry::WlRegistry>,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    /// `xdg_wm_base`：普通窗口必需，layer 表面用不到，因此允许缺失。
    xdg_shell: Option<xdg_wm_base::XdgWmBase>,
    lock_manager: Option<ext_session_lock_manager_v1::ExtSessionLockManagerV1>,
    lock: Option<LockEntry>,
    idle_notifier: Option<ext_idle_notifier_v1::ExtIdleNotifierV1>,
    /// 当前订阅的空闲阈值（秒）。配置变化时整体重建，因此这里记住它，
    /// 后接入的 seat 才能补建通知。
    idle_timeouts: Vec<u32>,
    /// 已创建的空闲通知对象，重建或退出时需要逐个 destroy。
    idle_notifications: Vec<IdleWatch>,
    gamma_manager:
        Option<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1>,
    /// 每个 output 的 gamma 控制对象，随 output 列表增减。
    gamma: Vec<GammaEntry>,
    /// `ext_workspace_manager_v1`：工作区列表的入口，合成器不支持时为 `None`。
    workspace_manager: Option<ext_workspace_manager_v1::ExtWorkspaceManagerV1>,
    /// `zwp_keyboard_shortcuts_inhibit_manager_v1`：临时屏蔽全局快捷键的入口。
    ///
    /// 设置窗口捕获新键位时，按下的组合往往正是「当前已被占用」的那一个：
    /// 合成器会先命中全局 binds 执行动作，窗口收不到这次按键。挂上抑制器后
    /// 合成器改为把按键转发给客户端，捕获才能拿到真实按键。
    inhibit_manager:
        Option<zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1>,
    /// 已创建的快捷键抑制器，按表面索引；表面销毁或主动释放时一并清掉。
    inhibitors:
        HashMap<SurfaceId, zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1>,
    /// 工作区分组对象。协议要求客户端持有它，否则合成器会销毁。
    workspace_groups:
        Vec<ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1>,
    /// 已知的工作区，按对象 id 索引。
    workspaces: HashMap<ObjectId, WorkspaceEntry>,
    /// 自上次 `done` 以来是否有变化，避免无变化时也下发快照。
    workspaces_dirty: bool,
    outputs: Vec<OutputEntry>,
    seats: Vec<SeatEntry>,
    /// `zwp_text_input_manager_v3`：接入输入法的入口，合成器不支持时为 `None`。
    text_input_manager: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    /// 当前 seat 上的文本输入对象，随第一个 seat 一起创建。
    text_input: Option<TextInputEntry>,
    surfaces: HashMap<SurfaceId, SurfaceEntry>,
    surface_ids: HashMap<ObjectId, SurfaceId>,
    next_surface: SurfaceId,
    events: VecDeque<Event>,
    pointer_focus: Option<SurfaceId>,
    pointer_xy: (f64, f64),
    /// 最近一次指针按下的 serial。
    ///
    /// `xdg_toplevel.move` / `resize` 只接受「发起这次交互的那个事件」的
    /// serial，因此必须原样保存按下事件里的值，不能自己造一个。
    pointer_serial: Option<u32>,
    keyboard_focus: Option<SurfaceId>,
    /// 合成器给的按键重复节奏：每秒次数与首次延迟（毫秒）。
    ///
    /// Wayland 的键盘协议只发按下 / 抬起，长按自动重复是客户端的活。没有
    /// `repeat_info` 的合成器（少数精简实现）就不重复，行为与协议一致。
    repeat_info: Option<(i32, i32)>,
    /// 当前正在重复的按键与下一次触发时刻。
    repeat: Option<Repeat>,
}

/// 一次长按的重复状态。
#[derive(Clone, Copy, Debug)]
struct Repeat {
    code: u32,
    next: Instant,
}

impl Default for State {
    fn default() -> Self {
        Self {
            registry: None,
            compositor: None,
            shm: None,
            layer_shell: None,
            xdg_shell: None,
            lock_manager: None,
            lock: None,
            idle_notifier: None,
            idle_timeouts: Vec::new(),
            idle_notifications: Vec::new(),
            gamma_manager: None,
            gamma: Vec::new(),
            workspace_manager: None,
            inhibit_manager: None,
            inhibitors: HashMap::new(),
            workspace_groups: Vec::new(),
            workspaces: HashMap::new(),
            workspaces_dirty: false,
            outputs: Vec::new(),
            seats: Vec::new(),
            text_input_manager: None,
            text_input: None,
            surfaces: HashMap::new(),
            surface_ids: HashMap::new(),
            next_surface: 1,
            events: VecDeque::new(),
            pointer_focus: None,
            pointer_xy: (0.0, 0.0),
            pointer_serial: None,
            keyboard_focus: None,
            repeat_info: None,
            repeat: None,
        }
    }
}

impl State {
    fn push(&mut self, event: Event) {
        self.events.push_back(event);
    }

    fn take_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    /// 按下开始计时：首次重复在 `delay` 之后，之后按 `rate` 每秒一次。
    ///
    /// 修饰键不参与重复——按住 Shift 只会不停刷「Shift 按下」，对上层没有
    /// 任何意义，还会把事件队列塞满。
    fn start_repeat(&mut self, code: u32) {
        self.repeat = None;
        let Some((rate, delay)) = self.repeat_info else {
            return;
        };
        if rate <= 0 || is_modifier(code) {
            return;
        }
        let delay = Duration::from_millis(delay.max(1) as u64);
        self.repeat = Some(Repeat {
            code,
            next: Instant::now() + delay,
        });
    }

    /// 键盘焦点换到新表面。
    ///
    /// 焦点一换，上一个表面的重复序列就再没人能把键抬起来，必须立刻清掉：
    /// 否则补发出来的按键会被塞进刚拿到焦点的新表面，表现就是「浮层刚呼出
    /// 就被一个没人按过的 Esc 收起」。合成器在焦点迁移时丢「松开」事件是常态，
    /// 不能指望它一定送到。
    fn focus_keyboard(&mut self, id: Option<SurfaceId>) {
        if self.keyboard_focus != id {
            self.repeat = None;
        }
        self.keyboard_focus = id;
    }

    /// 表面被销毁：它若正是键盘焦点，焦点与重复一起清掉，避免往已销毁的
    /// 表面继续补发按键。
    fn drop_keyboard_focus(&mut self, id: SurfaceId) {
        if self.keyboard_focus == Some(id) {
            self.keyboard_focus = None;
            self.repeat = None;
        }
    }

    /// 抬起停止重复；抬起的是别的键时不动当前重复。
    fn stop_repeat(&mut self, code: u32) {
        if self.repeat.is_some_and(|repeat| repeat.code == code) {
            self.repeat = None;
        }
    }

    /// 把到点的重复补进事件队列。
    ///
    /// 用「到点才发」而不是定时线程：主循环本来就有超时唤醒，把超时压到
    /// 下一次重复时刻即可，静止时依然只有一个阻塞点。一次最多补发几次，
    /// 避免进程被调度耽搁后一口气灌几百个按键。
    fn emit_repeats(&mut self, now: Instant) {
        let Some((rate, _)) = self.repeat_info else {
            return;
        };
        if rate <= 0 {
            return;
        }
        let Some(id) = self.keyboard_focus else {
            return;
        };
        let period = Duration::from_millis((1000 / rate) as u64);
        let mut fired = Vec::new();
        while let Some(repeat) = self.repeat.as_mut() {
            if now < repeat.next || fired.len() >= 8 {
                break;
            }
            fired.push(repeat.code);
            repeat.next += period;
            if repeat.next <= now {
                repeat.next = now + period;
            }
        }
        for code in fired {
            self.push(Event::Input {
                id,
                event: InputEvent::Key {
                    code,
                    pressed: true,
                },
            });
        }
    }

    /// 距下一次重复还有多少毫秒；没有待重复的按键时为 `None`。
    fn repeat_wait_ms(&self, now: Instant) -> Option<u32> {
        let repeat = self.repeat?;
        let wait = repeat.next.saturating_duration_since(now);
        Some(wait.as_millis().max(1) as u32)
    }

    fn find_output(&self, index: usize) -> Option<&OutputEntry> {
        self.outputs.get(index)
    }

    fn surface_of(&self, surface: &wl_surface::WlSurface) -> Option<SurfaceId> {
        self.surface_ids.get(&surface.id()).copied()
    }

    /// 当前工作区的一致快照：剔除已删除的，并按合成器给的坐标排序。
    fn workspace_snapshot(&self) -> Vec<WorkspaceInfo> {
        let mut list: Vec<WorkspaceInfo> = self
            .workspaces
            .values()
            .filter(|entry| !entry.removed)
            .map(|entry| entry.info.clone())
            .collect();
        // 同位置时用对象号兜底，避免哈希顺序变化让胶囊左右乱跳。
        list.sort_by_key(|info| (info.position, info.position_y, info.serial));
        list
    }
}

fn to_layer(layer: Layer) -> zwlr_layer_shell_v1::Layer {
    match layer {
        Layer::Background => zwlr_layer_shell_v1::Layer::Background,
        Layer::Bottom => zwlr_layer_shell_v1::Layer::Bottom,
        Layer::Top => zwlr_layer_shell_v1::Layer::Top,
        Layer::Overlay => zwlr_layer_shell_v1::Layer::Overlay,
    }
}

fn to_anchor(anchors: Anchors) -> zwlr_layer_surface_v1::Anchor {
    let mut out = zwlr_layer_surface_v1::Anchor::empty();
    if anchors.top {
        out |= zwlr_layer_surface_v1::Anchor::Top;
    }
    if anchors.bottom {
        out |= zwlr_layer_surface_v1::Anchor::Bottom;
    }
    if anchors.left {
        out |= zwlr_layer_surface_v1::Anchor::Left;
    }
    if anchors.right {
        out |= zwlr_layer_surface_v1::Anchor::Right;
    }
    out
}

fn to_keyboard(kb: Keyboard) -> zwlr_layer_surface_v1::KeyboardInteractivity {
    match kb {
        Keyboard::None => zwlr_layer_surface_v1::KeyboardInteractivity::None,
        Keyboard::OnDemand => {
            zwlr_layer_surface_v1::KeyboardInteractivity::OnDemand
        }
        Keyboard::Exclusive => {
            zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive
        }
    }
}

/// Wayland 客户端。
pub struct App {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    /// 额外唤醒 fd（IPC 监听线程、niri 事件订阅线程的管道读端）。
    ///
    /// 没有它，组件静止时会一直阻塞到超时，热重载要等到下一次时钟跳变才生效。
    /// 可以有多个：指令一条通道、合成器状态另一条，谁有动静都能立刻把
    /// `poll` 叫醒，不必让某一方去轮询别人的数据。
    wakes: Vec<RawFd>,
}

impl App {
    /// 连接合成器并收集全局对象。缺少 layer-shell 时直接失败，因为整套桌面
    /// 都依赖它。
    pub fn connect() -> Result<Self, Error> {
        let conn = Connection::connect_to_env()
            .map_err(|e| Error::Connect(e.to_string()))?;
        let mut queue = conn.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let mut state = State {
            registry: Some(registry),
            ..State::default()
        };
        queue
            .roundtrip(&mut state)
            .map_err(|e| Error::Protocol(e.to_string()))?;

        if state.compositor.is_none() {
            return Err(Error::MissingGlobal("wl_compositor"));
        }
        if state.shm.is_none() {
            return Err(Error::MissingGlobal("wl_shm"));
        }
        if state.layer_shell.is_none() {
            return Err(Error::MissingGlobal("zwlr_layer_shell_v1"));
        }
        state.push(Event::Ready);
        Ok(Self {
            conn,
            queue,
            state,
            wakes: Vec::new(),
        })
    }

    /// 当前已知的 output 列表。
    pub fn outputs(&self) -> Vec<OutputInfo> {
        self.state.outputs.iter().map(|o| o.info.clone()).collect()
    }

    /// 表面最近一次被合成器配置的尺寸。
    pub fn surface_size(&self, id: SurfaceId) -> Option<(u32, u32)> {
        self.state
            .surfaces
            .get(&id)
            .map(|entry| (entry.width, entry.height))
    }

    /// 创建并提交一个 layer 表面。
    pub fn create_layer(
        &mut self,
        options: &LayerOptions,
    ) -> Result<SurfaceId, Error> {
        let qh = self.queue.handle();
        self.state.create_layer(&qh, options)
    }

    /// 创建普通窗口（`xdg_toplevel`）。
    ///
    /// 与 [`App::create_layer`] 的差别只在角色：窗口会被合成器当作应用窗口
    /// 管理——平铺、聚焦、进任务列表、可被用户关闭。首个 [`Event::Configured`]
    /// 之前不能提交像素，因此这里只提交一次空表面来触发 configure。
    ///
    /// 合成器没有 `xdg_wm_base` 时返回 [`Error::MissingGlobal`]，调用方可以
    /// 退回 layer 表面。
    pub fn create_window(
        &mut self,
        options: &WindowOptions,
    ) -> Result<SurfaceId, Error> {
        let qh = self.queue.handle();
        self.state.create_window(&qh, options)
    }

    /// 打开一个普通应用窗口：`app_id` 取二进制名，标题由调用方给。
    ///
    /// 播放器、终端、文件管理器这些组件都只有「一个整窗」，窗口参数完全一样，
    /// 差别只有标题。`app_id` 必须与二进制同名，`yl render` 生成的窗口圆角与
    /// 阴影规则按这个名字匹配。
    pub fn open_app_window(
        &mut self,
        app_id: &str,
        title: &str,
        size: (u32, u32),
    ) -> Result<SurfaceId, String> {
        let options = WindowOptions::app(app_id, title, size.0, size.1);
        self.create_window(&options)
            .map_err(|error| error.to_string())
    }

    /// 捕获快捷键期间让合成器把全局键位透传给本窗口，返回是否真的挂上了。
    ///
    /// 不做这件事的话，按下「已被某个动作占用」的组合时，合成器会先执行那个
    /// 动作，窗口根本收不到按键——恰好是最需要改绑的那一类组合。
    ///
    /// 抑制器只在窗口持有键盘焦点时生效，因此窗口失焦后按键又会回到合成器，
    /// 不会把全局快捷键永久关掉。合成器不支持该协议时返回 `false`，调用方
    /// 照常进入捕获即可，只是碰到已占用的组合会被合成器抢走。
    pub fn inhibit_shortcuts(&mut self, id: SurfaceId) -> bool {
        if self.state.inhibitors.contains_key(&id) {
            return true;
        }
        let Some(manager) = self.state.inhibit_manager.as_ref() else {
            return false;
        };
        let Some(entry) = self.state.surfaces.get(&id) else {
            return false;
        };
        // 抑制器按 seat 生效：桌面只有一个 seat，取第一个即可。
        let Some(seat) =
            self.state.seats.iter().find_map(|entry| entry.wl.as_ref())
        else {
            return false;
        };
        let qh = self.queue.handle();
        let inhibitor =
            manager.inhibit_shortcuts(&entry.surface, seat, &qh, id);
        self.state.inhibitors.insert(id, inhibitor);
        let _ = self.queue.flush();
        true
    }

    /// 结束捕获：销毁抑制器，全局快捷键立刻恢复。
    pub fn release_shortcuts(&mut self, id: SurfaceId) {
        if let Some(inhibitor) = self.state.inhibitors.remove(&id) {
            inhibitor.destroy();
            let _ = self.queue.flush();
        }
    }

    /// 这个合成器能不能接输入法（有没有 `zwp_text_input_manager_v3`）。
    ///
    /// 不能时组件不必改变任何行为：键盘事件照旧直接到 [`InputEvent::Key`]，
    /// 只是没有输入法参与。
    pub fn supports_text_input(&self) -> bool {
        self.state.text_input.is_some()
    }

    /// 请输入法为这个表面激活，光标矩形用来摆放候选窗。
    ///
    /// 必须在表面已建好之后调用。合成器不一定立刻确认：`enter` 要等键盘
    /// 焦点真正落到这个表面才下发，那之前输入法不会产生任何文本。
    pub fn enable_text_input(
        &mut self,
        id: SurfaceId,
        cursor: CursorRect,
    ) -> bool {
        if !self.state.surfaces.contains_key(&id) {
            return false;
        }
        let Some(entry) = self.state.text_input.as_mut() else {
            return false;
        };
        entry.input.set_cursor_rectangle(
            cursor.x,
            cursor.y,
            cursor.width,
            cursor.height,
        );
        entry.input.enable();
        entry.input.commit();
        entry.enabled = Some(id);
        let _ = self.queue.flush();
        true
    }

    /// 光标移动后更新候选窗的落点。
    ///
    /// 协议要求「提交」才会生效，因此这里单独 commit 一次；没有请求过
    /// 文本输入的表面直接忽略，避免给没在输入的表面平白发包。
    pub fn set_text_cursor(&mut self, id: SurfaceId, cursor: CursorRect) {
        let Some(entry) = self.state.text_input.as_mut() else {
            return;
        };
        if entry.enabled != Some(id) {
            return;
        }
        entry.input.set_cursor_rectangle(
            cursor.x,
            cursor.y,
            cursor.width,
            cursor.height,
        );
        entry.input.commit();
        let _ = self.queue.flush();
    }

    /// 交还文本输入：输入法收起候选窗、退出拼写状态。
    pub fn disable_text_input(&mut self, id: SurfaceId) {
        let Some(entry) = self.state.text_input.as_mut() else {
            return;
        };
        if entry.enabled != Some(id) {
            return;
        }
        entry.input.disable();
        entry.input.commit();
        entry.enabled = None;
        let _ = self.queue.flush();
    }

    /// 让合成器接管一次窗口拖动（按住标题栏拖动窗口）。
    ///
    /// `xdg_toplevel.move` 的 serial 必须是「发起这次交互的指针按下事件」的
    /// serial：合成器用它确认拖动由真实点击引起，伪造或过期的值会被直接忽略。
    /// 因此本方法只能在处理指针按下事件的那一轮里调用。
    ///
    /// 请求只是入队，之后窗口位置完全由合成器决定；这里额外刷一次队列，让
    /// 拖动立刻跟手，不必等到下一次 `pump`。
    pub fn start_move(&mut self, id: SurfaceId) -> Result<(), Error> {
        let (seat, toplevel, serial) = self.interaction(id)?;
        toplevel._move(&seat, serial);
        self.queue.flush().map_err(wayland_err)?;
        Ok(())
    }

    /// 让合成器接管窗口边缘缩放。
    ///
    /// 与 [`App::start_move`] 同源，serial 必须是「发起这次交互的指针按下
    /// 事件」的值，因此只能在处理按下事件的那一轮里调用。
    pub fn start_resize(
        &mut self,
        id: SurfaceId,
        edges: ResizeEdges,
    ) -> Result<(), Error> {
        let edge = xdg_resize_edge(edges)
            .ok_or_else(|| Error::Protocol(String::from("没有指定缩放方向")))?;
        let (seat, toplevel, serial) = self.interaction(id)?;
        toplevel.resize(&seat, serial, edge);
        self.queue.flush().map_err(wayland_err)?;
        Ok(())
    }

    /// 按下点落在窗口边缘时请求缩放，返回是否真的接管了这次按下。
    ///
    /// 组件拿到 `true` 就不该再把它当界面点击处理：合成器已经开始缩放，
    /// 松手前鼠标可能已经跑到窗口外，界面命中测试的坐标不再有意义。
    pub fn resize_at(
        &mut self,
        id: SurfaceId,
        x: f64,
        y: f64,
        size: (u32, u32),
    ) -> bool {
        let (width, height) = (size.0 as f32, size.1 as f32);
        let Some(edges) = yl_core::window::resize_edges(
            x as f32,
            y as f32,
            width,
            height,
            yl_core::window::RESIZE_BORDER,
        ) else {
            return false;
        };
        self.start_resize(id, edges).is_ok()
    }

    /// 取「发起本次交互」需要的三件套：指针 serial、seat、窗口角色。
    ///
    /// `move` 与 `resize` 的协议要求完全相同，抽出来避免两处各写一遍。
    fn interaction(
        &self,
        id: SurfaceId,
    ) -> Result<(wl_seat::WlSeat, xdg_toplevel::XdgToplevel, u32), Error> {
        let serial = self.state.pointer_serial.ok_or_else(|| {
            Error::Protocol(String::from("没有可用的指针 serial"))
        })?;
        let seat = self
            .state
            .seats
            .iter()
            .find_map(|entry| entry.wl.clone())
            .ok_or(Error::MissingGlobal("wl_seat"))?;
        let toplevel = match self.state.surfaces.get(&id) {
            Some(entry) => match &entry.role {
                SurfaceRole::Window { toplevel, .. } => toplevel.clone(),
                _ => {
                    return Err(Error::Protocol(format!(
                        "表面 {id} 不是普通窗口"
                    )))
                }
            },
            None => return Err(Error::Protocol(format!("表面 {id} 不存在"))),
        };
        Ok((seat, toplevel, serial))
    }

    /// 当前工作区快照，按显示顺序排列。
    pub fn workspaces(&self) -> Vec<WorkspaceInfo> {
        self.state.workspace_snapshot()
    }

    /// 激活某个工作区。
    ///
    /// 请求只是入队，调用方应当继续 `pump`，由下一轮把请求刷给合成器；
    /// 这里额外刷一次，是为了让点击后立刻生效、不必等下一次事件。
    pub fn activate_workspace(&mut self, serial: u32) -> Result<(), Error> {
        let manager = self
            .state
            .workspace_manager
            .clone()
            .ok_or(Error::MissingGlobal("ext_workspace_manager_v1"))?;
        let entry = self
            .state
            .workspaces
            .values()
            .find(|entry| {
                !entry.removed
                    && entry.info.serial == serial
                    && entry.info.can_activate
            })
            .ok_or_else(|| {
                Error::Protocol(format!("工作区 {serial} 不存在或不可激活"))
            })?;
        entry.handle.activate();
        // 协议要求改动由 `commit` 收尾，合成器才会把它当成一次原子切换。
        manager.commit();
        self.queue.flush().map_err(wayland_err)?;
        Ok(())
    }

    /// 开始会话锁：为每个已连接的 output 建一个锁表面，然后请求合成器锁定。
    ///
    /// 返回的 `SurfaceId` 与 output 一一对应；锁表面同样用 [`App::commit_frame`]
    /// 提交像素，尺寸由合成器经 [`Event::Configured`] 下发。
    pub fn lock_session(&mut self) -> Result<Vec<SurfaceId>, Error> {
        let qh = self.queue.handle();
        self.state.lock_session(&qh)
    }

    /// 解锁并销毁锁对象。收到 [`Event::Locked`] 之后必须走这条路径。
    pub fn unlock_session(&mut self) {
        self.state.destroy_lock();
    }

    /// 为锁期间新接入的 output 补建锁表面，返回新增的表面。
    ///
    /// 协议要求客户端为随后出现的 output 也提供锁表面，否则新屏会露出桌面。
    pub fn ensure_lock_surfaces(&mut self) -> Result<Vec<SurfaceId>, Error> {
        let qh = self.queue.handle();
        self.state.add_lock_surfaces(&qh)
    }

    /// 订阅空闲阈值（秒）。传空切片即取消全部订阅。
    ///
    /// 每个阈值在每个 seat 上对应一个通知对象：合成器到点后回
    /// [`Event::IdleTimeout`]，用户恢复活动时回 [`Event::Activity`]。合成器
    /// 不支持该协议时返回 [`Error::MissingGlobal`]，调用方应降级为「不做空闲
    /// 动作」而不是退出——空闲策略是可选项，不该拖垮整个守护。
    pub fn set_idle_timeouts(&mut self, seconds: &[u32]) -> Result<(), Error> {
        let qh = self.queue.handle();
        self.state.set_idle_timeouts(&qh, seconds)
    }

    /// 把色温写进所有 output 的 gamma 表。`6500` 即恢复原色。
    ///
    /// 合成器不提供 `zwlr_gamma_control_manager_v1` 时返回
    /// [`Error::MissingGlobal`]，调用方应降级为「不做色温调节」而不是退出：
    /// 夜间色温是锦上添花的功能，不该拖垮整个守护。
    ///
    /// 表长由合成器下发（常见 256 或 4096），因此每块屏各生成一份，不做
    /// 跨屏复用——不同 GPU 驱动的 ramp 长度不一定一致。
    pub fn set_gamma(&mut self, kelvin: u32) -> Result<(), Error> {
        if self.state.gamma_manager.is_none() {
            return Err(Error::MissingGlobal("zwlr_gamma_control_manager_v1"));
        }
        let qh = self.queue.handle();
        // 控制对象要为每个 output 各建一个，而 output 可能是在首轮同步之后
        // 才枚举到的：所以每轮同步后都要补建一次，直到表长都拿到。
        // 只有首次写入会走多轮，之后表长已知，一次都不会多等。
        let mut waits = 0;
        loop {
            self.state.ensure_gamma_controls(&qh);
            let pending = self
                .state
                .gamma
                .iter()
                .any(|entry| entry.size == 0 && !entry.failed);
            if !pending || waits >= 3 {
                break;
            }
            waits += 1;
            self.queue
                .roundtrip(&mut self.state)
                .map_err(|error| Error::Protocol(error.to_string()))?;
        }

        let mut files = Vec::new();
        let mut applied = 0;
        for entry in &self.state.gamma {
            if entry.size == 0 || entry.failed {
                // 这个 output 明确拿不到 gamma 控制（多为驱动未实现），跳过。
                continue;
            }
            let table = yl_core::night::ramp(kelvin, entry.size as usize);
            let bytes: Vec<u8> =
                table.iter().flat_map(|value| value.to_le_bytes()).collect();
            let mut file = create_memfd("yl-gamma", bytes.len())?;
            file.write_all(&bytes).map_err(io_err)?;
            entry.control.set_gamma(file.as_fd());
            files.push(file);
            applied += 1;
        }

        // fd 随请求一起排队，必须先把请求刷出去再关闭文件，否则合成器拿到的
        // 可能是一个已关闭的描述符。
        self.queue.flush().map_err(wayland_err)?;
        drop(files);

        if applied == 0 {
            // 带上数量便于区分「没建出控制对象」和「表长一直没下发」。
            return Err(Error::MissingGlobal("gamma ramp"));
        }
        Ok(())
    }

    /// 销毁表面。
    ///
    /// 销毁一个正握着键盘的表面时，先把 keyboard interactivity 降成 `None`
    /// 再销毁：直接 destroy 只保证「这个表面没了」，合成器要不要立刻把键盘
    /// 焦点还给下层取决于它的实现。焦点还挂在已销毁表面上的那段时间里，
    /// 之后新建的 Exclusive 表面拿不到键盘（或被反复抢走），表现就是状态栏
    /// 上点哪个组件都没反应。显式交还键盘是客户端能做的最强保证。
    pub fn destroy_surface(&mut self, id: SurfaceId) {
        let focused = self.state.keyboard_focus == Some(id);
        // 表面没了就不能继续占着文本输入：否则输入法还以为光标在某个
        // 已经消失的表面上，候选窗会挂在半空。
        self.disable_text_input(id);
        // 抑制器绑在这个表面上，表面没了就必须一起销毁：留着它会让合成器
        // 以为「某个已经不存在的窗口仍要独占按键」。
        if let Some(inhibitor) = self.state.inhibitors.remove(&id) {
            inhibitor.destroy();
        }
        if let Some(entry) = self.state.surfaces.remove(&id) {
            self.state.surface_ids.remove(&entry.surface.id());
            match &entry.role {
                SurfaceRole::Layer(layer) => {
                    if focused {
                        layer.set_keyboard_interactivity(
                            zwlr_layer_surface_v1::KeyboardInteractivity::None,
                        );
                    }
                    layer.destroy();
                }
                SurfaceRole::Lock(lock) => lock.destroy(),
                SurfaceRole::Window { xdg, toplevel } => {
                    // 顺序固定：先销毁角色，再销毁角色容器，最后表面。
                    toplevel.destroy();
                    xdg.destroy();
                }
            }
            entry.surface.destroy();
        }
        // 被销毁的表面若正握着键盘焦点，焦点和重复序列一起作废：
        // 继续往它补发按键既无人接收，又会在下次呼出时串到新表面。
        self.state.drop_keyboard_focus(id);
        if focused {
            // 交还键盘与销毁一起刷出去，别拖到下一轮 pump：中间那一小段
            // 时间足够合成器把按键继续送给这个已经不存在的表面。
            let _ = self.queue.flush();
        }
        if let Some(lock) = self.state.lock.as_mut() {
            lock.surfaces.retain(|(_, surface)| *surface != id);
        }
    }

    /// 把表面的输入区域裁到 `(x, y, 宽, 高)`，单位是表面局部逻辑像素。
    ///
    /// 表面可以比可见内容大：Dock 两侧和上方留了一圈透明区域给悬停图标
    /// 放大。若整块表面都接指针，贴着 Dock 上沿点一下会被它吃掉，底下的
    /// 窗口就收不到点击。裁掉之后，透明部分对指针完全不存在。
    ///
    /// 区域在提交时才生效，这里顺手提交一次；之后再提交帧沿用同一块区域。
    pub fn set_input_region(
        &mut self,
        id: SurfaceId,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Result<(), Error> {
        let compositor = self
            .state
            .compositor
            .clone()
            .ok_or(Error::MissingGlobal("wl_compositor"))?;
        let Some(entry) = self.state.surfaces.get(&id) else {
            return Ok(());
        };
        let surface = entry.surface.clone();
        let qh = self.queue.handle();
        let region = compositor.create_region(&qh, ());
        region.add(x, y, width, height);
        surface.set_input_region(Some(&region));
        // 先提交再销毁：合成器在处理 set_input_region 时就把区域内容抄走了，
        // 但两个请求必须按顺序送到，否则可能先看到 destroy。
        surface.commit();
        region.destroy();
        self.queue.flush().map_err(wayland_err)?;
        Ok(())
    }

    /// 提交一帧预乘 ARGB8888 像素。
    pub fn commit_frame(
        &mut self,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), Error> {
        crate::check_argb(width, height, pixels)?;
        let qh = self.queue.handle();
        self.state
            .commit_frame(&qh, id, pixels, width, height, None)
    }

    /// 提交一帧，并声明只有 `damage` 覆盖的区域是新的。
    ///
    /// `damage` 是 `(x, y, 宽, 高)`；传 `None` 表示整帧都变了。空矩形
    /// 表示「和上一帧完全一致」——此时直接跳过提交，连一次 buffer 交换
    /// 都不做，合成器那边什么都不会发生。
    ///
    /// 像素缓冲仍然整帧写入：两个 buffer 轮流使用，各自都得保持完整内容，
    /// 否则换到另一个 buffer 时未被声明的区域会闪出两帧前的旧画面。省下
    /// 的是合成器一侧的重新合成面积，不是我们这边的拷贝量。
    pub fn commit_frame_damaged(
        &mut self,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
        damage: Option<(i32, i32, i32, i32)>,
    ) -> Result<(), Error> {
        crate::check_argb(width, height, pixels)?;
        let qh = self.queue.handle();
        self.state
            .commit_frame(&qh, id, pixels, width, height, damage)
    }

    /// 增量提交一帧：`pixels` 是完整镜像，但只有 `area` 是新内容。
    ///
    /// 与 [`App::commit_frame_damaged`] 的分工不同：那个方法仍然把整帧写进
    /// 共享内存（调用方每帧都给了完整新像素），这里只写 `area` 覆盖的行，
    /// 其余字节沿用上一次写入的内容。调用方必须保证脏区外的像素与上一帧
    /// 完全一致，否则那些「没声明的变化」会被合成器忽略，画面就对不上。
    pub fn commit_frame_incremental(
        &mut self,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
        area: (i32, i32, i32, i32),
    ) -> Result<(), Error> {
        crate::check_argb(width, height, pixels)?;
        let qh = self.queue.handle();
        self.state
            .commit_frame_incremental(&qh, id, pixels, width, height, area)
    }

    /// 直接在共享内存里画这一帧，调用方不必再准备整帧像素镜像。
    ///
    /// `paint` 会对两个 buffer 各调用一次，参数是 `(该格的整帧映射, 行距,
    /// 是否必须整帧重画)`：`area` 覆盖的行需要画，`full` 为真时则要画满整屏
    /// （新建的槽或尺寸刚变过，另一格还是空的）。返回后 damage 已经按需要
    /// 放大到整屏，调用方不必自己判断。
    ///
    /// 这是目前唯一不需要整帧镜像的路径：像素在画的过程中就直接落进共享
    /// 内存，省掉了每窗口一份 `宽×高×4` 的常驻缓冲，也省掉 `lseek` + `write`
    /// 的搬运。缺点是无法再做 [`crate::check_argb`] 那样的整帧校验——字节
    /// 直接写进池里，校验就得逐行读回来，反而更贵。
    pub fn commit_frame_direct(
        &mut self,
        id: SurfaceId,
        width: u32,
        height: u32,
        area: (i32, i32, i32, i32),
        paint: impl FnMut(&mut [u8], usize, bool),
    ) -> Result<(), Error> {
        let qh = self.queue.handle();
        self.state
            .commit_frame_direct(&qh, id, width, height, area, paint)
    }

    /// 派发事件，最多等待 `timeout_ms` 毫秒；返回本轮产生的事件。
    ///
    /// 可挂若干个额外唤醒 fd：任意一个写入后 `pump` 立刻返回，不必等超时
    /// 走完。fd 由调用方持有并保证存活。
    pub fn add_wake_fd(&mut self, fd: RawFd) {
        if !self.wakes.contains(&fd) {
            self.wakes.push(fd);
        }
    }

    /// 撤销一个之前挂上的唤醒 fd。
    pub fn remove_wake_fd(&mut self, fd: RawFd) {
        self.wakes.retain(|wake| *wake != fd);
    }

    /// 该表面是否已经提交过一帧、正等合成器回报上屏。
    ///
    /// 提交时登记的帧回调只会在这一帧真正显示到屏幕之后才触发；期间再提交
    /// 新帧没有意义（合成器还没把上一帧送出去），只会白白多一次 buffer 交换。
    pub fn awaiting_frame(&self, id: SurfaceId) -> bool {
        self.state
            .surfaces
            .get(&id)
            .is_some_and(|entry| entry.frame.is_some())
    }

    /// 这一轮是否该画：上一帧还没上屏就先让位。
    ///
    /// 表面不存在时视为可以画——调用方通常紧接着就会创建表面。
    pub fn ready_to_draw(&self, id: Option<SurfaceId>) -> bool {
        match id {
            Some(id) => !self.awaiting_frame(id),
            None => true,
        }
    }

    /// 动画节拍等待：上一帧还没上屏时等合成器回报帧事件，最长 `fallback_ms`
    /// 兜底；否则返回 0，立刻画下一帧。
    ///
    /// 拿它替换固定的 16ms 定时器：动画帧率自动跟随合成器刷新率，60Hz 屏
    /// 不会被画两遍，120Hz 屏也不会隔帧掉一次。合成器不回报时（表面被遮挡）
    /// 由 `fallback_ms` 兜底，不会卡死。
    pub fn frame_wait(&self, id: Option<SurfaceId>, fallback_ms: u32) -> u32 {
        match self.ready_to_draw(id) {
            true => 0,
            false => fallback_ms,
        }
    }

    /// 只挂一个唤醒 fd：先清空再挂，等价于 `remove_wake_fd` + `add_wake_fd`。
    ///
    /// `None` 表示取消全部。
    pub fn set_wake_fd(&mut self, fd: Option<RawFd>) {
        self.wakes.clear();
        if let Some(fd) = fd {
            self.wakes.push(fd);
        }
    }

    pub fn pump(&mut self, timeout_ms: u32) -> Result<Vec<Event>, Error> {
        // socket 是非阻塞的：发送缓冲满时 flush 会返回 EAGAIN，此时数据仍在
        // 内部队列里，下一轮继续发送即可，不能当致命错误。
        match self.queue.flush() {
            Ok(()) => {}
            Err(WaylandError::Io(error))
                if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => return Err(wayland_err(error)),
        }
        // 长按重复由客户端补发：先把已经到点的补进队列，再把等待时间压到
        // 下一次重复时刻，否则一次 poll 睡到兜底唤醒才动一格。
        let now = Instant::now();
        self.state.emit_repeats(now);
        let wait_ms = match self.state.repeat_wait_ms(now) {
            Some(wait) => timeout_ms.min(wait),
            None => timeout_ms,
        };
        let raw = self.queue.as_fd().as_raw_fd();
        if let Some(guard) = self.queue.prepare_read() {
            if poll_pair(raw, &self.wakes, wait_ms) {
                // poll 报可读并不保证 recvmsg 一定拿到数据（可能被别处读走或
                // 只是错误/挂断标志）。与上游 `blocking_read` 保持一致：EAGAIN
                // 视为「本轮没有消息」，直接进入 dispatch。
                match guard.read() {
                    Ok(_) => {}
                    Err(WaylandError::Io(error))
                        if error.kind() == ErrorKind::WouldBlock => {}
                    Err(error) => {
                        return Err(Error::Protocol(error.to_string()))
                    }
                }
            }
            for fd in &self.wakes {
                drain_wake(*fd);
            }
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| Error::Protocol(e.to_string()))?;
        // 等待期间也可能又到点了，收尾再补一次，事件在同一个返回里给上层。
        self.state.emit_repeats(Instant::now());
        Ok(self.state.take_events())
    }

    /// 长按重复还有多少毫秒到点；没有待重复的按键时返回 `None`。
    ///
    /// 组件把 PTY 等额外 fd 并进自己的一次 `poll` 时用它压短超时，否则长按
    /// 方向键要等到下一次兜底唤醒才动一格。
    pub fn repeat_wait_ms(&self) -> Option<u32> {
        self.state.repeat_wait_ms(Instant::now())
    }

    /// 同步往返一次，确保此前的请求都已被合成器处理。
    pub fn roundtrip(&mut self) -> Result<(), Error> {
        self.queue
            .roundtrip(&mut self.state)
            .map_err(|e| Error::Protocol(e.to_string()))?;
        Ok(())
    }

    /// 底层连接。后续组件要挂额外协议（如 wlr-foreign-toplevel）时从这里取。
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// 连接 fd。组件要把 PTY、socket 之类的额外事件源并进同一次 `poll` 时用它，
    /// 这样既不必用固定频率轮询，也不会让额外 fd 排在事件队列之后。
    pub fn poll_fd(&self) -> std::os::unix::io::RawFd {
        use std::os::fd::AsRawFd;
        self.queue.as_fd().as_raw_fd()
    }
}

/// 修饰键：不参与长按重复。
fn is_modifier(code: u32) -> bool {
    matches!(
        code,
        // 左右 Ctrl / Shift / Alt / Super
        29 | 42 | 54 | 56 | 97 | 100 | 125 | 126
    )
}

/// 等 Wayland 连接或任意一个唤醒 fd 可读。
fn poll_pair(fd: RawFd, wakes: &[RawFd], timeout_ms: u32) -> bool {
    // 0 号位固定是 Wayland socket，其余依次是唤醒 fd。唤醒 fd 数量很少
    // （一条 IPC、一条合成器状态），每次调用临时拼一个数组比长期持有
    // `pollfd` 更简单，省掉一处需要同步的生命周期。
    let mut fds: Vec<libc::pollfd> = Vec::with_capacity(wakes.len() + 1);
    fds.push(libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    for wake in wakes {
        fds.push(libc::pollfd {
            fd: *wake,
            events: libc::POLLIN,
            revents: 0,
        });
    }
    let result = unsafe {
        libc::poll(
            fds.as_mut_ptr(),
            fds.len() as libc::nfds_t,
            timeout_ms as i32,
        )
    };
    result > 0
}

/// 清空唤醒管道；读端非阻塞，读空即返回。
fn drain_wake(fd: RawFd) {
    let mut buf = [0u8; 64];
    loop {
        let read =
            unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if read <= 0 {
            break;
        }
    }
}

fn wayland_err(error: WaylandError) -> Error {
    Error::Protocol(error.to_string())
}

impl State {
    /// 重建空闲订阅。传空切片即完全取消订阅。
    ///
    /// 通知对象的超时在创建时就固定了，所以改阈值只能整体重建；相比让主循环
    /// 自己累计时间，交给合成器计时更准，也省掉每次 tick 的算术。
    fn set_idle_timeouts(
        &mut self,
        qh: &QueueHandle<State>,
        seconds: &[u32],
    ) -> Result<(), Error> {
        if self.idle_notifier.is_none() {
            return Err(Error::MissingGlobal("ext_idle_notifier_v1"));
        }
        for watch in self.idle_notifications.drain(..) {
            watch.notification.destroy();
        }
        self.idle_timeouts = seconds.to_vec();
        self.ensure_idle_notifications(qh);
        Ok(())
    }

    /// 为「还没有通知对象」的 (seat, 阈值) 组合补建通知。
    ///
    /// 幂等：`wl_seat` 与 `ext_idle_notifier_v1` 谁先到都会调用一次。
    fn ensure_idle_notifications(&mut self, qh: &QueueHandle<State>) {
        let Some(notifier) = self.idle_notifier.clone() else {
            return;
        };
        let timeouts = self.idle_timeouts.clone();
        // 先把 seat 代理取出来：下面要往 `idle_notifications` 里 push，
        // 直接借用 `self.seats` 会和可变借用冲突。
        let seats: Vec<(usize, wl_seat::WlSeat)> = self
            .seats
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                entry.wl.clone().map(|seat| (index, seat))
            })
            .collect();
        for (seat_index, seat) in seats {
            for seconds in &timeouts {
                let exists = self.idle_notifications.iter().any(|watch| {
                    watch.seat == seat_index && watch.seconds == *seconds
                });
                if exists {
                    continue;
                }
                let notification = notifier.get_idle_notification(
                    *seconds * 1000,
                    &seat,
                    qh,
                    *seconds,
                );
                self.idle_notifications.push(IdleWatch {
                    seat: seat_index,
                    seconds: *seconds,
                    notification,
                });
            }
        }
    }

    /// 为还没有文本输入对象的 seat 补建。
    ///
    /// 幂等：`zwp_text_input_manager_v3` 与 `wl_seat` 谁先到都会调用一次。
    /// 只建一个对象：桌面只有一套键盘焦点，多建出来的那几个永远收不到
    /// `enter`，反而让事件分不清该走哪份状态。
    fn ensure_text_input(&mut self, qh: &QueueHandle<State>) {
        if self.text_input.is_some() {
            return;
        }
        let Some(manager) = self.text_input_manager.clone() else {
            return;
        };
        let Some(seat) = self.seats.iter().find_map(|entry| entry.wl.clone())
        else {
            return;
        };
        let input = manager.get_text_input(&seat, qh, ());
        self.text_input = Some(TextInputEntry {
            input,
            enabled: None,
            entered: None,
            preedit: None,
            commit: None,
            delete: None,
        });
    }

    /// 为还没有 gamma 控制对象的 output 补建。
    ///
    /// 幂等：`zwlr_gamma_control_manager_v1` 与 `wl_output` 谁先到都会调用一次，
    /// 两个全局对象到达顺序不确定。
    fn ensure_gamma_controls(&mut self, qh: &QueueHandle<State>) {
        let Some(manager) = self.gamma_manager.clone() else {
            return;
        };
        // 先收集 output 代理，避免遍历 `self.outputs` 的同时往 `self.gamma` push。
        let outputs: Vec<(usize, wl_output::WlOutput)> = self
            .outputs
            .iter()
            .enumerate()
            .map(|(index, entry)| (index, entry.wl.clone()))
            .collect();
        for (index, output) in outputs {
            if self.gamma.iter().any(|entry| entry.output == index) {
                continue;
            }
            let control = manager.get_gamma_control(&output, qh, index);
            self.gamma.push(GammaEntry {
                output: index,
                control,
                size: 0,
                failed: false,
            });
        }
    }

    fn create_layer(
        &mut self,
        qh: &QueueHandle<State>,
        options: &LayerOptions,
    ) -> Result<SurfaceId, Error> {
        let compositor = self
            .compositor
            .clone()
            .ok_or(Error::MissingGlobal("wl_compositor"))?;
        let shell = self
            .layer_shell
            .clone()
            .ok_or(Error::MissingGlobal("zwlr_layer_shell_v1"))?;

        let id = self.next_surface;
        self.next_surface += 1;

        let surface = compositor.create_surface(qh, ());
        let output = options
            .output
            .and_then(|index| self.find_output(index))
            .map(|entry| entry.wl.clone());
        let layer = shell.get_layer_surface(
            &surface,
            output.as_ref(),
            to_layer(options.layer),
            options.namespace.clone(),
            qh,
            id,
        );

        layer.set_size(options.width, options.height);
        layer.set_anchor(to_anchor(options.anchors));
        layer.set_keyboard_interactivity(to_keyboard(options.keyboard));
        layer.set_margin(
            options.margin.top,
            options.margin.right,
            options.margin.bottom,
            options.margin.left,
        );
        let exclusive = if options.exclusive {
            // 0 表示「按表面高度预留」；表面比可见部分大时才需要显式给值。
            match options.reserved {
                0 => options.height as i32,
                reserved => reserved as i32,
            }
        } else if matches!(options.layer, Layer::Background) {
            -1
        } else {
            0
        };
        layer.set_exclusive_zone(exclusive);
        surface.commit();

        self.surface_ids.insert(surface.id(), id);
        self.surfaces.insert(
            id,
            SurfaceEntry {
                surface,
                role: SurfaceRole::Layer(layer),
                width: options.width,
                height: options.height,
                shm: None,
                frame: None,
            },
        );
        Ok(id)
    }

    fn create_window(
        &mut self,
        qh: &QueueHandle<State>,
        options: &WindowOptions,
    ) -> Result<SurfaceId, Error> {
        let compositor = self
            .compositor
            .clone()
            .ok_or(Error::MissingGlobal("wl_compositor"))?;
        let shell = self
            .xdg_shell
            .clone()
            .ok_or(Error::MissingGlobal("xdg_wm_base"))?;

        let id = self.next_surface;
        self.next_surface += 1;

        let surface = compositor.create_surface(qh, ());
        let xdg = shell.get_xdg_surface(&surface, qh, id);
        let toplevel = xdg.get_toplevel(qh, id);
        toplevel.set_title(options.title.clone());
        toplevel.set_app_id(options.app_id.clone());
        if options.min_size.0 > 0 && options.min_size.1 > 0 {
            toplevel.set_min_size(
                options.min_size.0 as i32,
                options.min_size.1 as i32,
            );
        }
        // 普通窗口必须先提交一次空表面，合成器才会下发首个 configure；
        // 在此之前 attach 任何 buffer 都是协议错误。
        surface.commit();

        self.surface_ids.insert(surface.id(), id);
        self.surfaces.insert(
            id,
            SurfaceEntry {
                surface,
                role: SurfaceRole::Window { xdg, toplevel },
                // configure 里宽高为 0 表示「客户端自己定」，此时沿用初始值。
                width: options.width,
                height: options.height,
                shm: None,
                frame: None,
            },
        );
        Ok(id)
    }

    fn lock_session(
        &mut self,
        qh: &QueueHandle<State>,
    ) -> Result<Vec<SurfaceId>, Error> {
        let compositor = self
            .compositor
            .clone()
            .ok_or(Error::MissingGlobal("wl_compositor"))?;
        let manager = self
            .lock_manager
            .clone()
            .ok_or(Error::MissingGlobal("ext_session_lock_manager_v1"))?;
        if self.lock.is_some() {
            return Err(Error::Protocol("会话锁已存在".to_string()));
        }

        // `manager.lock` 本身既是创建锁对象，也是请求合成器锁定；
        // 锁表面必须在这个对象创建之后、合成器回 `locked` 之前建好。
        let lock = manager.lock(qh, ());
        let mut surfaces = Vec::new();
        let mut ids = Vec::new();
        for (index, output) in self.outputs.iter().enumerate() {
            let id = self.next_surface;
            self.next_surface += 1;
            let surface = compositor.create_surface(qh, ());
            let lock_surface =
                lock.get_lock_surface(&surface, &output.wl, qh, id);
            // 首次 configure 之前提交表面属于协议错误，因此这里不 commit。
            self.surface_ids.insert(surface.id(), id);
            self.surfaces.insert(
                id,
                SurfaceEntry {
                    surface,
                    role: SurfaceRole::Lock(lock_surface),
                    width: 0,
                    height: 0,
                    shm: None,
                    frame: None,
                },
            );
            surfaces.push((index, id));
            ids.push(id);
        }
        self.lock = Some(LockEntry {
            lock,
            surfaces,
            locked: false,
        });
        Ok(ids)
    }

    /// 销毁锁对象与全部锁表面。已生效时走 `unlock_and_destroy`，否则走
    /// `destroy`——两者用错都是协议错误。
    fn destroy_lock(&mut self) {
        let Some(entry) = self.lock.take() else {
            return;
        };
        if entry.locked {
            entry.lock.unlock_and_destroy();
        } else {
            entry.lock.destroy();
        }
        for (_, id) in entry.surfaces {
            let Some(surface) = self.surfaces.remove(&id) else {
                continue;
            };
            self.surface_ids.remove(&surface.surface.id());
            if let SurfaceRole::Lock(lock) = surface.role {
                lock.destroy();
            }
            surface.surface.destroy();
        }
    }

    /// 为锁期间新接入的 output 补建锁表面。
    fn add_lock_surfaces(
        &mut self,
        qh: &QueueHandle<State>,
    ) -> Result<Vec<SurfaceId>, Error> {
        let Some(entry) = self.lock.as_ref() else {
            return Ok(Vec::new());
        };
        let lock = entry.lock.clone();
        let covered: Vec<usize> =
            entry.surfaces.iter().map(|(index, _)| *index).collect();
        let pending: Vec<(usize, wl_output::WlOutput)> = self
            .outputs
            .iter()
            .enumerate()
            .filter(|(index, _)| !covered.contains(index))
            .map(|(index, output)| (index, output.wl.clone()))
            .collect();
        if pending.is_empty() {
            return Ok(Vec::new());
        }

        let compositor = self
            .compositor
            .clone()
            .ok_or(Error::MissingGlobal("wl_compositor"))?;
        let mut ids = Vec::new();
        for (index, output) in pending {
            let id = self.next_surface;
            self.next_surface += 1;
            let surface = compositor.create_surface(qh, ());
            let lock_surface = lock.get_lock_surface(&surface, &output, qh, id);
            self.surface_ids.insert(surface.id(), id);
            self.surfaces.insert(
                id,
                SurfaceEntry {
                    surface,
                    role: SurfaceRole::Lock(lock_surface),
                    width: 0,
                    height: 0,
                    shm: None,
                    frame: None,
                },
            );
            if let Some(entry) = self.lock.as_mut() {
                entry.surfaces.push((index, id));
            }
            ids.push(id);
        }
        Ok(ids)
    }

    fn commit_frame(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
        damage: Option<(i32, i32, i32, i32)>,
    ) -> Result<(), Error> {
        self.commit_frame_impl(qh, id, pixels, width, height, damage, false)
    }

    /// 增量提交：`pixels` 是完整镜像，但只有 `area` 是新内容。
    ///
    /// 与整帧写入的差别只在共享内存那一侧：这里只搬脏区，其余字节沿用
    /// 上一次写入的内容。调用方必须保证脏区外的像素与上一帧完全一致。
    fn commit_frame_incremental(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
        area: (i32, i32, i32, i32),
    ) -> Result<(), Error> {
        self.commit_frame_impl(qh, id, pixels, width, height, Some(area), true)
    }

    /// 直接在共享内存里画这一帧，不再需要调用方准备整帧像素镜像。
    fn commit_frame_direct(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        width: u32,
        height: u32,
        area: (i32, i32, i32, i32),
        mut paint: impl FnMut(&mut [u8], usize, bool),
    ) -> Result<(), Error> {
        let Some(area) = clip_area(Some(area), width, height) else {
            return Ok(());
        };
        let (slot, _) = self.slot_for(qh, id, width, height)?;
        let (index, full) = slot.paint_direct(&mut paint)?;
        // 整帧重画时必须把 damage 放大到整屏，否则合成器只重新合成脏区，
        // 其余部分仍是旧 buffer 的缓存纹理，画面会前后对不上。
        let area = match full {
            true => (0, 0, width as i32, height as i32),
            false => area,
        };
        self.finish_frame(qh, id, index, area)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_frame_impl(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        pixels: &[u8],
        width: u32,
        height: u32,
        damage: Option<(i32, i32, i32, i32)>,
        incremental: bool,
    ) -> Result<(), Error> {
        // 先把 damage 夹到表面范围内；夹完是空的就说明这一帧什么都没变，
        // 连 attach 都不必做。
        let Some(area) = clip_area(damage, width, height) else {
            return Ok(());
        };
        let (slot, rebuild) = self.slot_for(qh, id, width, height)?;
        // 新分配的槽里什么都没有，增量写入只会在脏区外留下一片黑。
        let (index, full) = match incremental && !rebuild {
            true => slot.write_damage(pixels, area)?,
            false => (slot.write_frame(pixels)?, false),
        };
        let area = match full {
            true => (0, 0, width as i32, height as i32),
            false => area,
        };
        self.finish_frame(qh, id, index, area)
    }

    /// 取出（必要时重建）这个表面的共享内存槽。
    fn slot_for(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        width: u32,
        height: u32,
    ) -> Result<(&mut ShmSlot, bool), Error> {
        let shm = self.shm.clone().ok_or(Error::MissingGlobal("wl_shm"))?;
        let entry = match self.surfaces.get_mut(&id) {
            Some(entry) => entry,
            None => return Err(Error::Protocol(format!("未知表面 {id}"))),
        };
        let rebuild = match &entry.shm {
            Some(slot) => slot.width != width || slot.height != height,
            None => true,
        };
        if rebuild {
            entry.shm = None;
            entry.shm = Some(ShmSlot::new(&shm, qh, width, height)?);
        }
        let slot = entry
            .shm
            .as_mut()
            .ok_or_else(|| Error::Protocol("共享内存槽未就绪".to_string()))?;
        Ok((slot, rebuild))
    }

    /// 贴上新 buffer 并提交，登记下一帧回调。
    fn finish_frame(
        &mut self,
        qh: &QueueHandle<State>,
        id: SurfaceId,
        index: usize,
        area: (i32, i32, i32, i32),
    ) -> Result<(), Error> {
        let entry = match self.surfaces.get_mut(&id) {
            Some(entry) => entry,
            None => return Err(Error::Protocol(format!("未知表面 {id}"))),
        };
        let buffer = match entry.shm.as_ref() {
            Some(slot) => slot.buffer(index),
            None => {
                return Err(Error::Protocol("共享内存槽未就绪".to_string()))
            }
        };
        // 登记下一帧回调：合成器把这一帧显示出去之后才会触发它。
        // 动画按上屏节拍推进，而不是靠固定定时器猜一个接近的值。
        if entry.frame.is_none() {
            entry.frame = Some(entry.surface.frame(qh, id));
        }
        entry.surface.attach(Some(&buffer), 0, 0);
        entry.surface.damage(area.0, area.1, area.2, area.3);
        entry.surface.commit();
        Ok(())
    }
}

/// 把 damage 夹到表面范围内；夹完是空的返回 `None`（这一帧不必提交）。
fn clip_area(
    damage: Option<(i32, i32, i32, i32)>,
    width: u32,
    height: u32,
) -> Option<(i32, i32, i32, i32)> {
    let (x, y, w, h) = damage.unwrap_or((0, 0, width as i32, height as i32));
    let x0 = x.max(0).min(width as i32);
    let y0 = y.max(0).min(height as i32);
    let x1 = x.saturating_add(w).max(0).min(width as i32);
    let y1 = y.saturating_add(h).max(0).min(height as i32);
    match x1 <= x0 || y1 <= y0 {
        true => None,
        false => Some((x0, y0, x1 - x0, y1 - y0)),
    }
}

impl Dispatch<ext_workspace_manager_v1::ExtWorkspaceManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ext_workspace_manager_v1::ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_workspace_manager_v1::Event::WorkspaceGroup {
                workspace_group,
            } => {
                // 分组对象必须持有：一旦丢弃，合成器会销毁它并连带停发事件。
                state.workspace_groups.push(workspace_group);
            }
            ext_workspace_manager_v1::Event::Workspace { workspace } => {
                // 没有坐标时用到达顺序兜底，排序时才能稳定。
                let position = state.workspaces.len() as i32;
                let info = WorkspaceInfo {
                    position,
                    serial: workspace.id().protocol_id(),
                    ..WorkspaceInfo::default()
                };
                state.workspaces.insert(
                    workspace.id(),
                    WorkspaceEntry {
                        handle: workspace,
                        info,
                        removed: false,
                        has_coords: false,
                    },
                );
                state.workspaces_dirty = true;
            }
            ext_workspace_manager_v1::Event::Done => {
                // `done` 可能只是收尾一批无关变更，只有真的变了才下发快照。
                if state.workspaces_dirty {
                    state.workspaces_dirty = false;
                    let workspaces = state.workspace_snapshot();
                    state.push(Event::WorkspacesChanged { workspaces });
                }
            }
            ext_workspace_manager_v1::Event::Finished => {
                state.workspace_manager = None;
                state.workspace_groups.clear();
                state.workspaces.clear();
                state.workspaces_dirty = false;
                state.push(Event::WorkspacesChanged {
                    workspaces: Vec::new(),
                });
            }
            _ => {}
        }
    }

    // `workspace_group` / `workspace` 两个事件的参数都是 new_id：子对象由后端
    // 在这里创建。漏掉这段的话，niri 一发事件 wayland-client 就直接 panic
    // （"Missing event_created_child specialization"），表现为守护进程刚启动就退出。
    wayland_client::event_created_child!(State, ext_workspace_manager_v1::ExtWorkspaceManagerV1, [
        ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => (ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1, ()),
        ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => (ext_workspace_handle_v1::ExtWorkspaceHandleV1, ()),
    ]);
}

impl Dispatch<ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1, ()>
    for State
{
    fn event(
        _state: &mut Self,
        _proxy: &ext_workspace_group_handle_v1::ExtWorkspaceGroupHandleV1,
        _event: ext_workspace_group_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // 分组只用来把工作区按 output 归堆，状态栏展示的是扁平列表，
        // 因此这里只维持对象存活，不解释任何事件。
    }
}

impl Dispatch<ext_workspace_handle_v1::ExtWorkspaceHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &ext_workspace_handle_v1::ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let key = proxy.id();
        let mut dirty = false;
        if let Some(entry) = state.workspaces.get_mut(&key) {
            match event {
                ext_workspace_handle_v1::Event::Id { id } => {
                    entry.info.id = id;
                    dirty = true;
                }
                ext_workspace_handle_v1::Event::Name { name } => {
                    // 合成器不给坐标时退回「序号名」排序：niri 把工作区命名为
                    // 1、2、3，按名字排就是用户心里的自然顺序。
                    if !entry.has_coords {
                        if let Ok(index) = name.trim().parse::<i32>() {
                            entry.info.position = index;
                        }
                    }
                    entry.info.name = name;
                    dirty = true;
                }
                ext_workspace_handle_v1::Event::Coordinates { coordinates } => {
                    // 协议里的 `coordinates` 是 u32 数组，wayland-client 原样给成
                    // 字节序列，必须自己按小端拼回 u32 再比较，否则只会读到 0。
                    if let Some((x, y)) = decode_coords(&coordinates) {
                        entry.info.position = x as i32;
                        entry.info.position_y = y as i32;
                        entry.has_coords = true;
                        dirty = true;
                    }
                }
                ext_workspace_handle_v1::Event::State {
                    state: WEnum::Value(flags),
                } => {
                    entry.info.active =
                        flags.contains(ext_workspace_handle_v1::State::Active);
                    entry.info.urgent =
                        flags.contains(ext_workspace_handle_v1::State::Urgent);
                    entry.info.hidden =
                        flags.contains(ext_workspace_handle_v1::State::Hidden);
                    dirty = true;
                }
                ext_workspace_handle_v1::Event::Capabilities {
                    capabilities: WEnum::Value(flags),
                } => {
                    entry.info.can_activate = flags.contains(
                        ext_workspace_handle_v1::WorkspaceCapabilities::Activate,
                    );
                    dirty = true;
                }
                ext_workspace_handle_v1::Event::Removed => {
                    entry.removed = true;
                    dirty = true;
                }
                _ => {}
            }
        }
        if dirty {
            state.workspaces_dirty = true;
        }
    }
}

/// 把 `coordinates` 事件的字节序列解成网格坐标。
///
/// 协议定义是 `array`，元素类型 u32，小端打包。只要有一个分量就返回，
/// 缺第二个分量时按 0 处理（一维布局的合成器只发一个）。
fn decode_coords(bytes: &[u8]) -> Option<(u32, u32)> {
    let x = bytes.get(..4)?;
    let x = u32::from_le_bytes([x[0], x[1], x[2], x[3]]);
    let y = match bytes.get(4..8) {
        Some(y) => u32::from_le_bytes([y[0], y[1], y[2], y[3]]),
        None => 0,
    };
    Some((x, y))
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_compositor" => {
                    let proxy: wl_compositor::WlCompositor =
                        registry.bind(name, version.min(4), qh, ());
                    state.compositor = Some(proxy);
                }
                "wl_shm" => {
                    let proxy: wl_shm::WlShm =
                        registry.bind(name, version.min(1), qh, ());
                    state.shm = Some(proxy);
                }
                "zwlr_layer_shell_v1" => {
                    let proxy: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
                        registry.bind(name, version.min(4), qh, ());
                    state.layer_shell = Some(proxy);
                }
                "xdg_wm_base" => {
                    // v4 起多了 configure_bounds 与 wm_capabilities，绑定到 v4
                    // 既能拿到最新信息，又不必处理更高版本的变更。
                    let proxy: xdg_wm_base::XdgWmBase =
                        registry.bind(name, version.min(4), qh, ());
                    state.xdg_shell = Some(proxy);
                }
                "ext_session_lock_manager_v1" => {
                    let proxy: ext_session_lock_manager_v1::ExtSessionLockManagerV1 =
                        registry.bind(name, version.min(1), qh, ());
                    state.lock_manager = Some(proxy);
                }
                "ext_idle_notifier_v1" => {
                    let proxy: ext_idle_notifier_v1::ExtIdleNotifierV1 =
                        registry.bind(name, version.min(1), qh, ());
                    state.idle_notifier = Some(proxy);
                    // 全局对象可能晚于 `set_idle_timeouts` 到达（registry 是
                    // 流式的），此时把已记录的阈值补建到所有 seat 上。
                    state.ensure_idle_notifications(qh);
                }
                "zwlr_gamma_control_manager_v1" => {
                    let proxy: zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1 =
                        registry.bind(name, version.min(1), qh, ());
                    state.gamma_manager = Some(proxy);
                    // 与空闲通知同理：全局对象可能晚于 output 到达。
                    state.ensure_gamma_controls(qh);
                }
                "ext_workspace_manager_v1" => {
                    let proxy: ext_workspace_manager_v1::ExtWorkspaceManagerV1 =
                        registry.bind(name, version.min(1), qh, ());
                    state.workspace_manager = Some(proxy);
                }
                "zwp_keyboard_shortcuts_inhibit_manager_v1" => {
                    let proxy: zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 =
                        registry.bind(name, version.min(1), qh, ());
                    state.inhibit_manager = Some(proxy);
                }
                "zwp_text_input_manager_v3" => {
                    let proxy: zwp_text_input_manager_v3::ZwpTextInputManagerV3 =
                        registry.bind(name, version.min(1), qh, ());
                    state.text_input_manager = Some(proxy);
                    // 管理器与 seat 谁先到不确定，两边都补建一次。
                    state.ensure_text_input(qh);
                }
                "wl_seat" => {
                    let index = state.seats.len();
                    let proxy: wl_seat::WlSeat =
                        registry.bind(name, version.min(7), qh, index);
                    state.seats.push(SeatEntry {
                        wl: Some(proxy),
                        pointer: None,
                        keyboard: None,
                    });
                    state.ensure_idle_notifications(qh);
                    state.ensure_text_input(qh);
                }
                "wl_output" => {
                    let index = state.outputs.len();
                    let proxy: wl_output::WlOutput =
                        registry.bind(name, version.min(4), qh, index);
                    state.outputs.push(OutputEntry {
                        wl: proxy,
                        info: OutputInfo::default(),
                    });
                    // 新屏接入后补建 gamma 控制，否则这块屏不会被调色。
                    state.ensure_gamma_controls(qh);
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name: _ } => {}
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let mut changed = false;
        if let Some(entry) = state.outputs.get_mut(*index) {
            match event {
                wl_output::Event::Geometry { .. } => {}
                wl_output::Event::Mode { width, height, .. } => {
                    entry.info.width = width.max(0) as u32;
                    entry.info.height = height.max(0) as u32;
                }
                wl_output::Event::Scale { factor } => {
                    entry.info.scale = factor.max(1);
                }
                wl_output::Event::Name { name } => {
                    entry.info.name = name;
                }
                wl_output::Event::Description { .. } => {}
                wl_output::Event::Done => changed = true,
                _ => {}
            }
        }
        if changed {
            state.push(Event::OutputsChanged);
        }
    }
}

impl Dispatch<wl_seat::WlSeat, usize> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        index: &usize,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let entry = match state.seats.get_mut(*index) {
            Some(entry) => entry,
            None => return,
        };
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer)
                && entry.pointer.is_none()
            {
                entry.pointer = Some(seat.get_pointer(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard)
                && entry.keyboard.is_none()
            {
                entry.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                serial,
            } => {
                if let Some(id) = state.surface_of(&surface) {
                    state.pointer_focus = Some(id);
                    state.pointer_xy = (surface_x, surface_y);
                    _proxy.set_cursor(serial, None, 0, 0);
                    state.push(Event::Input {
                        id,
                        event: InputEvent::PointerEnter {
                            x: surface_x,
                            y: surface_y,
                        },
                    });
                }
            }
            wl_pointer::Event::Leave { .. } => {
                if let Some(id) = state.pointer_focus.take() {
                    state.push(Event::Input {
                        id,
                        event: InputEvent::PointerLeave,
                    });
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(id) = state.pointer_focus {
                    state.pointer_xy = (surface_x, surface_y);
                    state.push(Event::Input {
                        id,
                        event: InputEvent::PointerMotion {
                            x: surface_x,
                            y: surface_y,
                        },
                    });
                }
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: key_state,
                ..
            } => {
                if let Some(id) = state.pointer_focus {
                    let pressed = matches!(
                        key_state,
                        WEnum::Value(wl_pointer::ButtonState::Pressed)
                    );
                    // 记住按下时的 serial：`xdg_toplevel.move` 要求「触发本次
                    // 交互的那个事件」的 serial，合成器据此确认这次拖动是被
                    // 真实点击发起的。
                    if pressed {
                        state.pointer_serial = Some(serial);
                    }
                    let (x, y) = state.pointer_xy;
                    state.push(Event::Input {
                        id,
                        event: InputEvent::PointerButton {
                            button: PointerButton::from_linux(button),
                            pressed,
                            x,
                            y,
                        },
                    });
                }
            }
            wl_pointer::Event::Axis { value, .. } => {
                if let Some(id) = state.pointer_focus {
                    state.push(Event::Input {
                        id,
                        event: InputEvent::PointerAxis { value },
                    });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                let id = state.surface_of(&surface);
                state.focus_keyboard(id);
                // 通知上层「焦点到手了」：浮层据此把随后的焦点丢失当用户
                // 操作，而不是表面映射阶段的重分配噪声。
                if let Some(id) = id {
                    state.push(Event::FocusGained { id });
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                // 焦点被别的表面拿走：除了清掉记录，还要通知上层，
                // 浮层才能像原生弹出层那样自动收起。
                if let Some(id) = state.keyboard_focus.take() {
                    // 焦点走了就不该继续往这个表面补发重复。
                    state.repeat = None;
                    state.push(Event::FocusLost { id });
                }
            }
            wl_keyboard::Event::Key {
                key,
                state: key_state,
                ..
            } => {
                if let Some(id) = state.keyboard_focus {
                    let pressed = matches!(
                        key_state,
                        WEnum::Value(wl_keyboard::KeyState::Pressed)
                    );
                    // niri（smithay）转发给客户端的就是原始 evdev 码，keymap 表
                    // 也按 evdev 码索引，因此这里原样传递，不做任何偏移换算。
                    // 若再减 8，所有按键都会往前错位八格（a→u、b→'），修饰键
                    // 也会失效。
                    match pressed {
                        true => state.start_repeat(key),
                        false => state.stop_repeat(key),
                    }
                    state.push(Event::Input {
                        id,
                        event: InputEvent::Key { code: key, pressed },
                    });
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat_info = Some((rate, delay));
                if rate <= 0 {
                    state.repeat = None;
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_locked,
                group,
                ..
            } => {
                if let Some(id) = state.keyboard_focus {
                    state.push(Event::Input {
                        id,
                        event: InputEvent::Modifiers {
                            depressed: mods_depressed,
                            locked: mods_locked,
                            group,
                        },
                    });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, SurfaceId> for State {
    fn event(
        state: &mut Self,
        proxy: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let mut configure = None;
        let mut closed = false;
        if let Some(entry) = state.surfaces.get_mut(id) {
            match event {
                zwlr_layer_surface_v1::Event::Configure {
                    serial,
                    width,
                    height,
                } => {
                    proxy.ack_configure(serial);
                    entry.width = width;
                    entry.height = height;
                    configure = Some((width, height));
                }
                zwlr_layer_surface_v1::Event::Closed => closed = true,
                _ => {}
            }
        }
        if let Some((width, height)) = configure {
            state.push(Event::Configured {
                id: *id,
                width,
                height,
            });
        }
        if closed {
            state.push(Event::Closed { id: *id });
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _event: <zwp_text_input_manager_v3::ZwpTextInputManagerV3 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // 管理器本身没有事件：所有内容都走它建出来的 `zwp_text_input_v3`。
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // `Done` 要把攒下的一批内容交给上层，而 `push` 又要可变借用
        // `state`：先在块里取完数据、把借用收干净，再统一发出去。
        if let zwp_text_input_v3::Event::Done { .. } = event {
            let batch = {
                let Some(entry) = state.text_input.as_mut() else {
                    return;
                };
                // 事件该发给谁：优先用合成器点名的表面，其次用本端请求
                // 激活的那个。两者都没有说明这批内容与任何表面无关。
                let Some(id) = entry.entered.or(entry.enabled) else {
                    return;
                };
                let mut batch: Vec<TextInputEvent> = Vec::new();
                if let Some((text, cursor)) = entry.preedit.take() {
                    batch.push(TextInputEvent::Preedit { text, cursor });
                }
                if let Some(text) = entry.commit.take() {
                    batch.push(TextInputEvent::Commit { text });
                }
                if let Some((before, after)) = entry.delete.take() {
                    batch.push(TextInputEvent::Delete { before, after });
                }
                (id, batch)
            };
            for event in batch.1 {
                state.push(Event::TextInput { id: batch.0, event });
            }
            return;
        }
        // `Enter` 要先查表把 `wl_surface` 换成表面下标，这一步借用 `state`
        // 自身；先做完再拿 `text_input` 的可变借用，否则借用冲突。
        if let zwp_text_input_v3::Event::Enter { surface } = &event {
            let id = state.surface_of(surface);
            if let Some(entry) = state.text_input.as_mut() {
                entry.entered = id;
            }
            return;
        }
        let Some(entry) = state.text_input.as_mut() else {
            return;
        };
        match event {
            zwp_text_input_v3::Event::Leave { .. } => {
                entry.entered = None;
            }
            // 协议把预编辑、上屏、删除攒成一批，`done` 才让它们同时生效；
            // 这里先记下来，等 `done` 一次性交出去，顺序才不会乱。
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_end,
                ..
            } => {
                // 协议允许把 `text` 发成 null，语义等同于空串（清掉预编辑）。
                // `cursor_end` 是插入点在串内的字节位置；`cursor_begin` 只在
                // 画选区时才有意义，应用这边不画选区，取末端就够了。
                entry.preedit = Some((text.unwrap_or_default(), cursor_end));
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                entry.commit = Some(text.unwrap_or_default());
            }
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                entry.delete = Some((before_length, after_length));
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_session_lock_manager_v1::ExtSessionLockManagerV1, ()>
    for State
{
    fn event(
        _state: &mut Self,
        _proxy: &ext_session_lock_manager_v1::ExtSessionLockManagerV1,
        _event: <ext_session_lock_manager_v1::ExtSessionLockManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_session_lock_v1::ExtSessionLockV1, ()> for State {
    fn event(
        state: &mut Self,
        _proxy: &ext_session_lock_v1::ExtSessionLockV1,
        event: ext_session_lock_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => {
                if let Some(lock) = state.lock.as_mut() {
                    lock.locked = true;
                }
                state.push(Event::Locked);
            }
            ext_session_lock_v1::Event::Finished => {
                // 合成器不再使用这个锁对象：销毁它并让上层退出。
                state.destroy_lock();
                state.push(Event::LockFinished);
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_session_lock_surface_v1::ExtSessionLockSurfaceV1, SurfaceId>
    for State
{
    fn event(
        state: &mut Self,
        proxy: &ext_session_lock_surface_v1::ExtSessionLockSurfaceV1,
        event: ext_session_lock_surface_v1::Event,
        id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            // 必须先 ack，之后才允许提交第一帧。
            proxy.ack_configure(serial);
            if let Some(entry) = state.surfaces.get_mut(id) {
                entry.width = width;
                entry.height = height;
            }
            state.push(Event::Configured {
                id: *id,
                width,
                height,
            });
        }
    }
}

impl Dispatch<ext_idle_notifier_v1::ExtIdleNotifierV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &ext_idle_notifier_v1::ExtIdleNotifierV1,
        _event: ext_idle_notifier_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// 空闲通知的用户数据就是订阅时的阈值（秒），因此收到事件不必再查表。
impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, u32> for State {
    fn event(
        state: &mut Self,
        _proxy: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        seconds: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => {
                state.push(Event::IdleTimeout { seconds: *seconds });
            }
            ext_idle_notification_v1::Event::Resumed => {
                state.push(Event::Activity);
            }
            _ => {}
        }
    }
}

/// 管理器本身没有事件，绑定成功即可创建抑制器。
impl
    Dispatch<
        zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
        (),
    > for State
{
    fn event(
        _state: &mut Self,
        _proxy: &zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
        _event: <zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// 抑制器会告知「现在是否真的生效」，但捕获逻辑不依赖它：
/// 合成器没把抑制器挂到焦点表面上时，按键照常走全局 binds，用户再按一次即可。
impl
    Dispatch<
        zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1,
        SurfaceId,
    > for State
{
    fn event(
        _state: &mut Self,
        _proxy: &zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1,
        _event: zwp_keyboard_shortcuts_inhibitor_v1::Event,
        _id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// 管理器本身没有事件，绑定成功即可创建控制对象。
impl Dispatch<zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1, ()>
    for State
{
    fn event(
        _state: &mut Self,
        _proxy: &zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
        _event: <zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

/// 控制对象的用户数据是 output 下标，因此事件回来不必再查表。
impl Dispatch<zwlr_gamma_control_v1::ZwlrGammaControlV1, usize> for State {
    fn event(
        state: &mut Self,
        proxy: &zwlr_gamma_control_v1::ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        index: &usize,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => {
                if let Some(entry) =
                    state.gamma.iter_mut().find(|entry| entry.output == *index)
                {
                    entry.size = size;
                }
            }
            zwlr_gamma_control_v1::Event::Failed => {
                // 这个 output 拿不到 gamma 调色（虚拟输出、驱动不支持，或别
                // 的客户端已独占）。对象留着只当占位：`ensure_gamma_controls`
                // 看见它就不会再建，写表时也跳过，避免反复重建换来一串失败。
                proxy.destroy();
                if let Some(entry) =
                    state.gamma.iter_mut().find(|entry| entry.output == *index)
                {
                    entry.failed = true;
                    entry.size = 0;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _state: &mut Self,
        proxy: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        // 合成器用 ping 探测客户端是否还活着，必须回 pong，否则会被判为卡死。
        if let xdg_wm_base::Event::Ping { serial } = event {
            proxy.pong(serial);
        }
    }
}

/// 把抽象的四条边映射成 `xdg_toplevel.resize` 的八向枚举。
///
/// 角落同时命中两条轴，按协议给出的对角枚举优先；一条边都没命中返回
/// `None`，由调用方拒绝请求而不是发一条无效 resize。
fn xdg_resize_edge(edges: ResizeEdges) -> Option<xdg_toplevel::ResizeEdge> {
    use xdg_toplevel::ResizeEdge;
    Some(match (edges.top, edges.bottom, edges.left, edges.right) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, false, false, false) => ResizeEdge::Top,
        (false, true, false, false) => ResizeEdge::Bottom,
        (false, false, true, false) => ResizeEdge::Left,
        (false, false, false, true) => ResizeEdge::Right,
        _ => return None,
    })
}

/// `xdg_surface` 的 configure 与 `xdg_toplevel` 的 configure 是两条独立事件，
/// 前者带 serial 且必须 ack，后者只给出尺寸。因此尺寸先在 toplevel 侧记到
/// [`SurfaceEntry`]，等 `xdg_surface.configure` 到达再 ack 并对外发一条事件。
impl Dispatch<xdg_surface::XdgSurface, SurfaceId> for State {
    fn event(
        state: &mut Self,
        proxy: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            proxy.ack_configure(serial);
            let size = state
                .surfaces
                .get(id)
                .map(|entry| (entry.width, entry.height));
            if let Some((width, height)) = size {
                state.push(Event::Configured {
                    id: *id,
                    width,
                    height,
                });
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, SurfaceId> for State {
    fn event(
        state: &mut Self,
        _proxy: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                // 0 表示「客户端自己决定」，此时保留原来的尺寸。
                if let Some(entry) = state.surfaces.get_mut(id) {
                    if width > 0 {
                        entry.width = width as u32;
                    }
                    if height > 0 {
                        entry.height = height as u32;
                    }
                }
            }
            xdg_toplevel::Event::Close => {
                state.push(Event::Closed { id: *id });
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _event: <zwlr_layer_shell_v1::ZwlrLayerShellV1 as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_compositor::WlCompositor,
        _event: <wl_compositor::WlCompositor as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_region::WlRegion, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_region::WlRegion,
        _event: <wl_region::WlRegion as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm_pool::WlShmPool,
        _event: <wl_shm_pool::WlShmPool as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_buffer::WlBuffer,
        _event: wl_buffer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(
        _state: &mut Self,
        _proxy: &wl_surface::WlSurface,
        _event: wl_surface::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_callback::WlCallback, SurfaceId> for State {
    fn event(
        state: &mut Self,
        _proxy: &wl_callback::WlCallback,
        event: wl_callback::Event,
        id: &SurfaceId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            // 回调只触发一次：清掉登记位，下一次提交才能再登记。
            if let Some(entry) = state.surfaces.get_mut(id) {
                entry.frame = None;
            }
            state.events.push_back(Event::Frame { id: *id });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_decode_as_little_endian_u32_pairs() {
        // niri 竖排工作区：1 在 (0,0)，2 在 (0,1)。
        assert_eq!(decode_coords(&[0, 0, 0, 0, 0, 0, 0, 0]), Some((0, 0)));
        assert_eq!(decode_coords(&[0, 0, 0, 0, 1, 0, 0, 0]), Some((0, 1)));
        // 一维布局只发一个分量。
        assert_eq!(decode_coords(&[3, 0, 0, 0]), Some((3, 0)));
        // 空数组或残片忽略。
        assert_eq!(decode_coords(&[]), None);
        assert_eq!(decode_coords(&[1, 2]), None);
    }

    #[test]
    fn modifiers_are_excluded_from_repeat() {
        // 按住 Shift / Ctrl / Alt / Super 不该刷重复事件。
        for code in [29, 42, 54, 56, 97, 100, 125, 126] {
            assert!(is_modifier(code));
        }
        assert!(!is_modifier(108));
        assert!(!is_modifier(30));
    }

    #[test]
    fn holding_arrow_repeats_until_released() {
        // 25 次/秒、首延迟 1ms：这是最常见的终端节奏。
        let mut state = State {
            repeat_info: Some((25, 1)),
            keyboard_focus: Some(7),
            ..State::default()
        };
        state.start_repeat(108);

        let now = Instant::now();
        state.emit_repeats(now + Duration::from_millis(200));
        let events = state.take_events();
        assert!(!events.is_empty());
        assert!(events.iter().all(|event| matches!(
            event,
            Event::Input {
                id: 7,
                event: InputEvent::Key {
                    code: 108,
                    pressed: true
                }
            }
        )));

        state.stop_repeat(108);
        state.emit_repeats(now + Duration::from_secs(2));
        assert!(state.take_events().is_empty());
    }

    #[test]
    fn repeat_waits_for_the_delay_before_firing() {
        let mut state = State {
            repeat_info: Some((25, 400)),
            keyboard_focus: Some(1),
            ..State::default()
        };
        state.start_repeat(108);

        // 还没到首延迟，什么都不该发，等待时间应落在剩余延迟附近。
        state.emit_repeats(Instant::now());
        assert!(state.take_events().is_empty());
        let wait = state.repeat_wait_ms(Instant::now()).unwrap();
        assert!(wait <= 400);
    }

    #[test]
    fn no_repeat_info_means_no_repeat() {
        let mut state = State {
            keyboard_focus: Some(1),
            ..State::default()
        };
        state.start_repeat(108);
        assert!(state.repeat.is_none());
        assert!(state.repeat_wait_ms(Instant::now()).is_none());
    }

    #[test]
    fn focus_change_drops_the_previous_repeat() {
        let mut state = State {
            repeat_info: Some((25, 1)),
            keyboard_focus: Some(1),
            ..State::default()
        };
        // 按下 Esc 后焦点被新表面拿走：松开事件不会再来，重复必须作废。
        state.start_repeat(1);
        state.focus_keyboard(Some(2));

        let now = Instant::now();
        state.emit_repeats(now + Duration::from_secs(2));
        assert!(state.take_events().is_empty(), "旧表面的重复不该串到新表面");
        assert_eq!(state.keyboard_focus, Some(2));
    }

    #[test]
    fn same_focus_keeps_the_repeat() {
        let mut state = State {
            repeat_info: Some((25, 1)),
            keyboard_focus: Some(1),
            ..State::default()
        };
        state.start_repeat(108);
        state.focus_keyboard(Some(1));

        let now = Instant::now();
        state.emit_repeats(now + Duration::from_millis(200));
        assert!(!state.take_events().is_empty());
    }

    #[test]
    fn destroying_the_focused_surface_drops_focus_and_repeat() {
        let mut state = State {
            repeat_info: Some((25, 1)),
            keyboard_focus: Some(4),
            ..State::default()
        };
        state.start_repeat(1);
        state.drop_keyboard_focus(4);

        assert_eq!(state.keyboard_focus, None);
        assert!(state.repeat.is_none());
        state.emit_repeats(Instant::now() + Duration::from_secs(2));
        assert!(state.take_events().is_empty());
    }
}
