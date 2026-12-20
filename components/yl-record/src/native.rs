//! 自研采集后端：`zwlr_screencopy_v1` 抓帧，原始帧经管道交给 `ffmpeg` 编码。
//!
//! 与 `wf-recorder` 后端的分工差别在于「谁去抓屏」：这里由我们自己连合成器、
//! 自己申请共享内存帧，`ffmpeg` 只负责编码容器。好处是录屏不再依赖任何外部
//! 录屏工具，只要系统有 `ffmpeg` 就能用；代价是抓屏循环跑在独立线程里，
//! 由 [`Native`] 用一组原子开关控制启停与暂停。
//!
//! 线程模型：
//!
//! - Wayland 对象不跨线程，因此连接、`wl_output`、帧缓冲全部活在采集线程里；
//! - 主线程只碰 [`Native`] 的三个原子量（模式 / 结束标志 / 错误槽）；
//! - 启动时用一次性通道做握手：线程把「首帧已抓到且编码器已起来」回报给
//!   主线程，失败则把原因原样抛回去，HUD 才能显示可读的错误。
//!
//! 暂停不是 `SIGSTOP`，而是「不再往管道写帧」：编码器收到的是定帧率流，
//! 暂停期间不产生帧，时间轴自然连续，恢复后不会多出一段静止画面。

use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, RawFd};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use wayland_client::globals::{
    registry_queue_init, GlobalList, GlobalListContents,
};
use wayland_client::protocol::{
    wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_frame_v1::{
    Event as FrameEvent, ZwlrScreencopyFrameV1,
};
use wayland_protocols_wlr::screencopy::v1::client::zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1;

use yl_core::config::RecordFormat;

/// 采集线程模式：正常录制。
const RUN: u8 = 1;
/// 采集线程模式：暂停（不抓帧、不写管道）。
const PAUSED: u8 = 2;
/// 采集线程模式：收尾退出。
const STOP: u8 = 0;

/// 停止时等编码器收尾的上限，超时强杀。
const FINISH_TIMEOUT: Duration = Duration::from_secs(2);
/// 停止时主线程最多等采集线程这么久，超过就脱离线程。
const STOP_GRACE: Duration = Duration::from_millis(250);
/// 暂停时的空转间隔。
const IDLE_POLL: Duration = Duration::from_millis(50);
/// 单帧等待上限：合成器迟迟不回 `ready` 就判定这一帧失败。
const GRAB_TIMEOUT: Duration = Duration::from_millis(750);
/// 一帧写进编码器管道的上限：超时说明编码器已经跟不上。
const WRITE_TIMEOUT: Duration = Duration::from_millis(2_000);

/// 一帧共享内存的几何信息。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Info {
    width: u32,
    height: u32,
    stride: u32,
}

impl Info {
    /// 按行首尾相接后真正要送进编码器的字节数。
    fn packed_len(&self) -> usize {
        self.width as usize * 4 * self.height as usize
    }

    fn row_len(&self) -> usize {
        self.width as usize * 4
    }
}

/// 映射到进程地址空间的共享内存；只读，写入方是合成器。
struct Mapping {
    ptr: *mut u8,
    len: usize,
}

impl Mapping {
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len);
        }
    }
}

/// 当前这一帧占用的协议对象与内存。
///
/// 帧缓冲跨帧复用：合成器对同一输出给的格式、步长是稳定的，复用一块共享
/// 内存能省掉每帧一次 `memfd` + `mmap` + `munmap` 的开销。
#[derive(Default)]
struct Slot {
    info: Option<Info>,
    format: Option<wl_shm::Format>,
    pool: Option<wl_shm_pool::WlShmPool>,
    buffer: Option<wl_buffer::WlBuffer>,
    map: Option<Mapping>,
    ready: bool,
    failed: bool,
    error: Option<String>,
}

impl Slot {
    /// 重置单帧状态，保留已经申请好的帧缓冲。
    fn reset(&mut self) {
        self.ready = false;
        self.failed = false;
    }

    /// 彻底释放协议对象与映射；采集线程收尾时调用。
    fn clear(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            buffer.destroy();
        }
        if let Some(pool) = self.pool.take() {
            pool.destroy();
        }
        self.map = None;
        self.info = None;
        self.format = None;
        self.error = None;
        self.reset();
    }
}

/// 采集线程里的协议状态。
#[derive(Default)]
struct Worker {
    shm: Option<wl_shm::WlShm>,
    manager: Option<ZwlrScreencopyManagerV1>,
    output: Option<wl_output::WlOutput>,
    slot: Slot,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Worker {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Worker {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: <ZwlrScreencopyManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for Worker {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: FrameEvent,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            FrameEvent::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                let format = match format.into_result() {
                    Ok(format) => format,
                    Err(_) => {
                        state.slot.error =
                            Some(String::from("合成器给出了未知的像素格式"));
                        state.slot.failed = true;
                        return;
                    }
                };
                match ensure_buffer(state, qh, format, width, height, stride) {
                    Ok(buffer) => frame.copy(&buffer),
                    Err(error) => {
                        state.slot.error = Some(error);
                        state.slot.failed = true;
                    }
                }
            }
            FrameEvent::Ready { .. } => state.slot.ready = true,
            FrameEvent::Failed => state.slot.failed = true,
            _ => {}
        }
    }
}

/// 拿到一块可用的帧缓冲：格式与几何不变就复用，变了才重新申请。
fn ensure_buffer(
    state: &mut Worker,
    qh: &QueueHandle<Worker>,
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
) -> Result<wl_buffer::WlBuffer, String> {
    let info = Info {
        width,
        height,
        stride,
    };
    if state.slot.format == Some(format) && state.slot.info == Some(info) {
        if let Some(buffer) = state.slot.buffer.clone() {
            return Ok(buffer);
        }
    }
    let Some(shm) = state.shm.as_ref() else {
        return Err(String::from("合成器不提供 wl_shm"));
    };
    let size = stride as usize * height as usize;
    if size == 0 {
        return Err(String::from("合成器给出的帧尺寸为 0"));
    }
    let file = memfd(size)?;
    let map = map_read(&file, size)?;
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        width as i32,
        height as i32,
        stride as i32,
        format,
        qh,
        (),
    );
    drop(file);
    if let Some(old) = state.slot.buffer.take() {
        old.destroy();
    }
    if let Some(old) = state.slot.pool.take() {
        old.destroy();
    }
    state.slot.buffer = Some(buffer.clone());
    state.slot.pool = Some(pool);
    state.slot.map = Some(map);
    state.slot.info = Some(info);
    state.slot.format = Some(format);
    Ok(buffer)
}

fn memfd(size: usize) -> Result<File, String> {
    let fd = unsafe {
        libc::memfd_create(
            b"yl-record-frame\0".as_ptr() as *const libc::c_char,
            libc::MFD_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(format!(
            "创建共享内存失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size as u64)
        .map_err(|error| format!("设置共享内存长度失败：{error}"))?;
    Ok(file)
}

fn map_read(file: &File, size: usize) -> Result<Mapping, String> {
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(format!(
            "映射共享内存失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(Mapping {
        ptr: ptr as *mut u8,
        len: size,
    })
}

/// 挑第一个 `wl_output` 作为录制目标。
fn pick_output(
    globals: &GlobalList,
    qh: &QueueHandle<Worker>,
) -> Result<wl_output::WlOutput, String> {
    let list = globals.contents().clone_list();
    let Some(global) =
        list.iter().find(|global| global.interface == "wl_output")
    else {
        return Err(String::from("合成器没有报告任何输出"));
    };
    globals
        .bind::<wl_output::WlOutput, Worker, ()>(
            qh,
            global.name.min(global.version).min(4)..=4,
            (),
        )
        .map_err(|error| format!("绑定输出失败：{error}"))
}

/// 抓一帧：发请求，反复派发直到 `ready` / `failed` 或超时。
///
/// 关键点：`copy` 之后合成器不会立刻回 `ready` —— 它要先渲染、再把像素写进
/// 共享内存，这一步可能落在下一个合成帧上。所以不能只跑一次 `roundtrip`
/// 就断言「没有帧」，而要一直派发到 `ready` 为止；`roundtrip` 每轮都带回一个
/// `wl_display.sync`，既能保证请求被 flush 出去，也给了超时检查的机会。
fn grab(
    worker: &mut Worker,
    qh: &QueueHandle<Worker>,
    queue: &mut EventQueue<Worker>,
) -> Result<(), String> {
    worker.slot.reset();
    let Some(manager) = worker.manager.as_ref() else {
        return Err(String::from("录屏管理器已释放"));
    };
    let Some(output) = worker.output.as_ref() else {
        return Err(String::from("录制目标已释放"));
    };
    let frame = manager.capture_output(1, output, qh, ());
    let deadline = Instant::now() + GRAB_TIMEOUT;
    let outcome = loop {
        if worker.slot.failed {
            break Err(worker
                .slot
                .error
                .take()
                .unwrap_or_else(|| String::from("合成器拒绝了这一帧")));
        }
        if worker.slot.ready {
            break Ok(());
        }
        if Instant::now() >= deadline {
            break Err(String::from("等待合成器返回帧超时"));
        }
        if let Err(error) = queue.roundtrip(worker) {
            break Err(format!("等待帧失败：{error}"));
        }
    };
    frame.destroy();
    outcome
}

/// 把这一帧像素送进编码器；步长比行宽大时逐行压紧。
///
/// 管道是 `O_NONBLOCK` 的：编码器一时吃不下一帧时短暂等待，而不是让采集
/// 线程死等在被写满的管道上——那样连「停止」都要等到下一帧才生效。
fn write_frame(slot: &Slot, stdin: &ChildStdin) -> Result<(), String> {
    let Some(info) = slot.info else {
        return Err(String::from("帧缺少尺寸"));
    };
    let Some(map) = slot.map.as_ref() else {
        return Err(String::from("帧缺少像素"));
    };
    let data = map.bytes();
    let row = info.row_len();
    let fd = stdin.as_raw_fd();
    if info.stride as usize == row {
        write_all(fd, &data[..info.packed_len()])?;
    } else {
        for index in 0..info.height as usize {
            let start = index * info.stride as usize;
            write_all(fd, &data[start..start + row])?;
        }
    }
    Ok(())
}

/// 写满一段像素；`EAGAIN` 时小睡再试，超时判定编码器跟不上。
fn write_all(fd: RawFd, mut data: &[u8]) -> Result<(), String> {
    let deadline = Instant::now() + WRITE_TIMEOUT;
    while !data.is_empty() {
        let written =
            unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
        if written > 0 {
            data = &data[written as usize..];
            continue;
        }
        if written == 0 {
            return Err(String::from("编码器管道已关闭"));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::WouldBlock {
            return Err(format!("写入编码器失败：{error}"));
        }
        if Instant::now() >= deadline {
            return Err(String::from("编码器处理不过来：写入超时"));
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

/// 把 `wl_shm` 的像素格式映射成 `ffmpeg` 的 `-pix_fmt`。
///
/// `wl_shm` 的格式名按小端字节序描述通道，所以 `Xrgb8888` 在内存里是
/// `B G R X`，对应 `ffmpeg` 的 `bgra`；`Xbgr8888` 则是 `R G B X`。
fn pix_fmt(format: wl_shm::Format) -> Result<&'static str, String> {
    match format {
        wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => Ok("bgra"),
        wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => Ok("rgba"),
        other => Err(format!("不支持的像素格式：{other:?}")),
    }
}

/// 需要挂进编码器的音频输入：系统音频走默认监听，麦克风走 `YL_MIC_DEVICE`
/// 或 PulseAudio 的默认源。两者都开时交给 `amix` 混音。
fn audio_devices(audio: bool, mic: bool) -> Vec<String> {
    let mut devices = Vec::new();
    if audio {
        devices.push(String::from("@DEFAULT_MONITOR@"));
    }
    if mic {
        let device = std::env::var("YL_MIC_DEVICE")
            .unwrap_or_else(|_| String::from("default"));
        devices.push(device);
    }
    devices
}

/// 起 `ffmpeg`：标准输入吃原始帧，可选再挂音频。
///
/// `-max_interleave_delta 0` 是这里的关键：`mp4` 默认会把视频包攒到能和音频
/// 包交错才落盘，录制不足十秒时文件只有几十字节的头。关掉这个缓冲后，包
/// 一到就写，短录制也能立刻得到可播放的文件。
fn spawn_ffmpeg(
    path: &Path,
    format: RecordFormat,
    fps: u32,
    info: Info,
    shm_format: wl_shm::Format,
    audio: bool,
    mic: bool,
) -> Result<(Child, ChildStdin), String> {
    let pixel = pix_fmt(shm_format)?;
    let devices = audio_devices(audio, mic);
    let even = info.width % 2 != 0 || info.height % 2 != 0;
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", pixel])
        .args(["-s", &format!("{}x{}", info.width, info.height)])
        .args(["-r", &fps.max(1).to_string(), "-i", "-"]);
    for device in &devices {
        command.args(["-f", "pulse", "-i", device]);
    }
    if devices.len() > 1 {
        // 两路音频要混音，缩放与混音必须放进同一个 filter_complex，
        // 否则 `-vf` 会和 `-filter_complex` 抢同一个输出流。
        let scale = if even {
            "scale=trunc(iw/2)*2:trunc(ih/2)*2"
        } else {
            "null"
        };
        command
            .arg("-filter_complex")
            .arg(format!(
                "[0:v]{scale}[v];[1:a][2:a]amix=inputs=2:duration=longest[a]"
            ))
            .args(["-map", "[v]", "-map", "[a]"]);
    } else {
        if even {
            command.args(["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"]);
        }
        if !devices.is_empty() {
            command.args(["-map", "0:v", "-map", "1:a"]);
        }
    }
    match format {
        RecordFormat::Mp4 => {
            command.args(["-c:v", "libx264", "-preset", "veryfast"]);
            command.args(["-crf", "23", "-pix_fmt", "yuv420p"]);
        }
        RecordFormat::Webm => {
            command.args(["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "32"]);
            command.args(["-pix_fmt", "yuv420p"]);
        }
    }
    if !devices.is_empty() {
        let codec = match format {
            RecordFormat::Mp4 => "aac",
            RecordFormat::Webm => "libopus",
        };
        command.args(["-c:a", codec]).arg("-shortest");
    }
    command
        .args(["-max_interleave_delta", "0", "-flush_packets", "1"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 ffmpeg 失败：{error}"))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| String::from("无法接管 ffmpeg 标准输入"))?;
    set_nonblocking(stdin.as_raw_fd())?;
    Ok((child, stdin))
}

/// 把管道设成非阻塞：编码器一时吃不下一帧时，采集线程能先看停止标志。
fn set_nonblocking(fd: RawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(format!(
            "读取管道状态失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    let set =
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if set < 0 {
        return Err(format!(
            "设置管道非阻塞失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// 等编码器把尾巴写完；超时直接强杀，不让 HUD 卡住。
fn finish(mut child: Child) {
    let mut waited = Duration::ZERO;
    while waited < FINISH_TIMEOUT {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(_) => break,
        }
        thread::sleep(Duration::from_millis(50));
        waited += Duration::from_millis(50);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 采集线程主体：连合成器 → 抓首帧 → 起编码器 → 循环抓帧。
fn capture(
    path: &Path,
    format: RecordFormat,
    fps: u32,
    audio: bool,
    mic: bool,
    mode: &AtomicU8,
    boot: &mpsc::Sender<Result<(), String>>,
) -> Result<(), String> {
    let connection = Connection::connect_to_env()
        .map_err(|error| format!("连接 Wayland 失败：{error}"))?;
    let (globals, mut queue) = registry_queue_init::<Worker>(&connection)
        .map_err(|error| format!("枚举全局对象失败：{error}"))?;
    let qh = queue.handle().clone();

    let mut worker = Worker {
        shm: Some(
            globals
                .bind::<wl_shm::WlShm, Worker, ()>(&qh, 1..=1, ())
                .map_err(|error| format!("绑定 wl_shm 失败：{error}"))?,
        ),
        manager: Some(
            globals
                .bind::<ZwlrScreencopyManagerV1, Worker, ()>(&qh, 1..=1, ())
                .map_err(|error| {
                    format!("合成器不支持录屏协议 zwlr_screencopy_v1：{error}")
                })?,
        ),
        output: Some(pick_output(&globals, &qh)?),
        slot: Slot::default(),
    };

    grab(&mut worker, &qh, &mut queue)?;
    let info = worker
        .slot
        .info
        .ok_or_else(|| String::from("首帧没有尺寸信息"))?;
    let shm_format = worker
        .slot
        .format
        .ok_or_else(|| String::from("首帧没有像素格式"))?;
    let (child, stdin) =
        spawn_ffmpeg(path, format, fps, info, shm_format, audio, mic)?;
    write_frame(&worker.slot, &stdin)?;
    worker.slot.reset();
    let _ = boot.send(Ok(()));

    let budget = Duration::from_millis(u64::from(1000 / fps.max(1)));
    let mut frames = 0u64;
    let mut grab_sum = Duration::ZERO;
    let mut write_sum = Duration::ZERO;
    let mut tick = Instant::now();
    loop {
        match mode.load(Ordering::SeqCst) {
            STOP => break,
            PAUSED => {
                thread::sleep(IDLE_POLL);
                continue;
            }
            _ => {}
        }
        let started = Instant::now();
        grab(&mut worker, &qh, &mut queue)?;
        let grabbed = started.elapsed();
        write_frame(&worker.slot, &stdin)?;
        let wrote = started.elapsed() - grabbed;
        frames += 1;
        grab_sum += grabbed;
        write_sum += wrote;
        if tick.elapsed() >= Duration::from_secs(1) {
            eprintln!(
                "[native] fps={frames} grab={}us write={}us",
                grab_sum.as_micros() / u128::from(frames),
                write_sum.as_micros() / u128::from(frames)
            );
            frames = 0;
            grab_sum = Duration::ZERO;
            write_sum = Duration::ZERO;
            tick = Instant::now();
        }
        worker.slot.reset();
        let spent = started.elapsed();
        if spent < budget {
            thread::sleep(budget - spent);
        }
    }

    worker.slot.clear();
    drop(stdin);
    finish(child);
    Ok(())
}

/// 采集线程的对外句柄。
///
/// 起采集完全不阻塞调用方：线程先把首帧抓下来、把编码器拉起来，结果通过
/// `boot` 通道回报；主线程在事件循环里用 [`Native::poll_boot`] 轮询即可。
/// 之前这里是同步 `recv_timeout`，一旦合成器慢半拍，整条 HUD 就跟着卡住。
pub struct Native {
    mode: Arc<AtomicU8>,
    finished: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    boot: Option<mpsc::Receiver<Result<(), String>>>,
    booted: bool,
    thread: Option<JoinHandle<()>>,
}

impl Native {
    /// 起采集；立刻返回，首帧与编码器的就绪状态由 [`Self::poll_boot`] 给出。
    pub fn start(
        path: &Path,
        format: RecordFormat,
        fps: u32,
        audio: bool,
        mic: bool,
    ) -> Result<Self, String> {
        let mode = Arc::new(AtomicU8::new(RUN));
        let finished = Arc::new(AtomicBool::new(false));
        let error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (boot, ready) = mpsc::channel();

        let path = path.to_path_buf();
        let thread_mode = Arc::clone(&mode);
        let thread_finished = Arc::clone(&finished);
        let thread_error = Arc::clone(&error);
        let thread = thread::spawn(move || {
            let outcome =
                capture(&path, format, fps, audio, mic, &thread_mode, &boot);
            if let Err(error) = outcome {
                if let Ok(mut slot) = thread_error.lock() {
                    slot.get_or_insert(error);
                }
                let _ = boot.send(Err(String::from("采集线程已退出")));
            }
            thread_finished.store(true, Ordering::SeqCst);
        });

        Ok(Self {
            mode,
            finished,
            error,
            boot: Some(ready),
            booted: false,
            thread: Some(thread),
        })
    }

    /// 轮询启动握手；`Some(Ok)` 表示采集已经真的在跑，`Some(Err)` 是失败原因。
    ///
    /// 这个函数永不阻塞，因此可以放心地每帧调用一次。
    pub fn poll_boot(&mut self) -> Option<Result<(), String>> {
        if self.booted {
            return None;
        }
        let boot = self.boot.as_ref()?;
        match boot.try_recv() {
            Ok(Ok(())) => {
                self.boot = None;
                self.booted = true;
                Some(Ok(()))
            }
            Ok(Err(_)) => {
                self.boot = None;
                Some(Err(self.reason()))
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.boot = None;
                Some(Err(self.reason()))
            }
        }
    }

    /// 启动握手是否已经成功完成。
    pub fn booted(&self) -> bool {
        self.booted
    }

    /// 失败原因；线程还没来得及写错误槽时给一句兜底文案。
    fn reason(&self) -> String {
        self.error
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .unwrap_or_else(|| String::from("采集线程提前退出"))
    }

    /// 采集线程是否还活着。
    pub fn active(&self) -> bool {
        !self.finished.load(Ordering::SeqCst)
    }

    /// 采集线程中途失败时的原因。
    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|slot| slot.clone())
    }

    /// 收尾：停帧、关管道、等编码器写完。
    ///
    /// 只等 [`STOP_GRACE`]，超过就直接脱离线程：线程会在下一次模式检查时
    /// 自己退出并回收编码器，界面不会为了等 ffmpeg 收尾而卡住。
    pub fn stop(&mut self) -> bool {
        self.mode.store(STOP, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else {
            return false;
        };
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if self.finished.load(Ordering::SeqCst) {
                let _ = thread.join();
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        drop(thread);
        true
    }

    /// 暂停：不再抓帧。
    pub fn suspend(&mut self) -> bool {
        if !self.active() {
            return false;
        }
        self.mode.store(PAUSED, Ordering::SeqCst);
        true
    }

    /// 继续：恢复抓帧。
    pub fn resume(&mut self) -> bool {
        if !self.active() {
            return false;
        }
        self.mode.store(RUN, Ordering::SeqCst);
        true
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_len_ignores_padding() {
        let info = Info {
            width: 4,
            height: 3,
            stride: 32,
        };
        assert_eq!(info.row_len(), 16);
        assert_eq!(info.packed_len(), 48);
        assert!(info.stride as usize > info.row_len());
    }

    #[test]
    fn run_pause_stop_are_distinct_modes() {
        assert_ne!(RUN, PAUSED);
        assert_ne!(RUN, STOP);
        assert_ne!(PAUSED, STOP);
    }
}
