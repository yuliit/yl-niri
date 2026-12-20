//! 系统托盘：接管 `org.kde.StatusNotifierWatcher`，把第三方应用的托盘图标
//! 收进状态栏右岛。
//!
//! 托盘协议（StatusNotifierItem）分两半：宿主（watcher + host）负责宣告
//! 「这台机器上有一个托盘」，应用启动后把自己注册进来；图标则要通过
//! `org.freedesktop.DBus.Properties` 逐个向应用取。总线读写放在独立线程，
//! 主线程只交换两条通道：事件（图标快照变了）与指令（点了某个图标）。
//!
//! 取图标走「发请求 + 记下序列号 + 稍后对号入座」的异步方式，而不是阻塞等
//! 应答：应用可能正忙，阻塞一次就会把整个状态栏拖住。
//!
//! 没有应用注册时右岛不会多出一格，所以本模块失败（总线连不上、名字被别的
//! 托盘占用）时只需打一行日志，状态栏其余部分照常工作。

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

/// 托盘图标的像素图：已转成 RGBA，画的时候按目标尺寸最近邻缩放。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 一个托盘图标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    /// 应用自报的名字，用作无障碍名称与调试输出。
    pub title: String,
    /// 应用给的像素图；只给了图标名时为空，退回内置图元。
    pub pixmap: Option<Pixmap>,
}

impl Icon {
    /// 是不是输入法的托盘项。
    ///
    /// fcitx / ibus 会各自注册一个 StatusNotifierItem，但它们只报名字不报
    /// 像素图；状态栏右岛本来就有自己的输入法图标，再留一个空白方框既重复
    /// 又看不出是什么，所以识别出来交给调用方跳过。
    pub fn is_input_method(&self) -> bool {
        let title = self.title.to_lowercase();
        ["input method", "fcitx", "ibus", "输入法"]
            .iter()
            .any(|key| title.contains(key))
    }
}

/// 一帧托盘快照。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// 版本号，每变一次加一；主循环用它判断要不要重绘。
    pub version: u64,
    pub icons: Vec<Icon>,
}

/// 托盘宿主句柄。
pub struct Tray {
    events: Receiver<Snapshot>,
    commands: Sender<Command>,
}

/// 主线程发给总线线程的指令。
enum Command {
    /// 左键激活；`secondary` 为真表示右键。
    Activate { index: usize, secondary: bool },
    /// 重新读一遍所有图标。
    Refresh,
}

impl Tray {
    /// 拉起总线线程；失败时返回一个永远没有事件的句柄。
    pub fn spawn() -> Self {
        let (events, event_rx) = mpsc::channel();
        let (command_tx, commands) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("yl-bar-tray".into())
            .spawn(move || imp::serve(events, commands));
        if let Err(error) = spawned {
            eprintln!("[yl-bar] 启动托盘线程失败：{error}");
        }
        Self {
            events: event_rx,
            commands: command_tx,
        }
    }

    /// 取出最新的快照；没变化时返回 `None`。
    pub fn poll(&self) -> Option<Snapshot> {
        self.events.try_iter().last()
    }

    /// 让总线线程重新读一遍图标。
    pub fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }

    /// 激活第 `index` 个图标。
    pub fn activate(&self, index: usize, secondary: bool) -> bool {
        self.commands
            .send(Command::Activate { index, secondary })
            .is_ok()
    }
}

mod imp {
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender};

    use yl_dbus::conn::{Conn, Failure};
    use yl_dbus::message::{Message, ERROR, METHOD_CALL, METHOD_RETURN};
    use yl_dbus::wire::Value;

    use super::{Command, Icon, Pixmap, Snapshot};

    /// 宿主名字：占住它，应用才会往这里注册。
    const SERVICE: &str = "org.kde.StatusNotifierWatcher";
    const OBJECT: &str = "/StatusNotifierWatcher";
    const IFACE: &str = "org.kde.StatusNotifierWatcher";
    const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
    const PROPS: &str = "org.freedesktop.DBus.Properties";
    const BUS: &str = "org.freedesktop.DBus";
    /// 右岛最多放这么多个托盘图标，再多就把右岛撑爆了。
    const MAX_ITEMS: usize = 8;
    /// 图标最多保留这个边长；应用给的 128×128 大图对 16px 图标没有意义。
    const MAX_PIXMAP: u32 = 64;

    const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.kde.StatusNotifierWatcher">
    <method name="RegisterStatusNotifierItem">
      <arg name="service" type="s" direction="in"/>
    </method>
    <method name="RegisterStatusNotifierHost">
      <arg name="service" type="s" direction="in"/>
    </method>
    <property name="RegisteredStatusNotifierItems" type="as" access="read"/>
    <property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
    <property name="ProtocolVersion" type="i" access="read"/>
    <signal name="StatusNotifierItemRegistered">
      <arg name="service" type="s"/>
    </signal>
    <signal name="StatusNotifierItemUnregistered">
      <arg name="service" type="s"/>
    </signal>
    <signal name="StatusNotifierHostRegistered"/>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface" type="s" direction="in"/>
      <arg name="property" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="GetAll">
      <arg name="interface" type="s" direction="in"/>
      <arg name="props" type="a{sv}" direction="out"/>
    </method>
  </interface>
</node>"#;

    /// 注册进来的一个应用。
    struct Item {
        /// 稳定编号：条目会被移除，用下标对号会错位。
        id: u64,
        /// 应用在总线上的名字（可能是唯一名，也可能是独占名）。
        service: String,
        path: String,
        title: String,
        pixmap: Option<Pixmap>,
    }

    /// 已发出、尚未等到应答的请求。
    enum Pending {
        /// 取 `IconPixmap` 属性。
        Pixmap(u64),
        /// 取 `Title` 属性。
        Title(u64),
        /// 问总线这个应用还在不在。
        Owner(u64),
    }

    pub(super) fn serve(events: Sender<Snapshot>, commands: Receiver<Command>) {
        let mut conn = match Conn::connect_session() {
            Ok(conn) => conn,
            Err(error) => {
                eprintln!("[yl-bar] 托盘连不上会话总线：{error}");
                return;
            }
        };
        if let Err(error) = conn.request_name(SERVICE) {
            // 别的托盘宿主（waybar 之类）已经在跑，让位即可。
            eprintln!("[yl-bar] 托盘宿主名被占用，停用系统托盘：{error}");
            return;
        }
        eprintln!("[yl-bar] 已接管 {SERVICE}");

        let mut items: Vec<Item> = Vec::new();
        let mut pending: HashMap<u32, Pending> = HashMap::new();
        let mut version: u64 = 0;
        let mut published = Snapshot::default();
        let mut next_id = 0u64;

        loop {
            match conn.recv() {
                Ok(message) => handle(
                    &mut conn,
                    &mut items,
                    &mut pending,
                    &mut next_id,
                    message,
                ),
                Err(Failure::Timeout) => {}
                Err(Failure::Closed(error)) => {
                    eprintln!("[yl-bar] 托盘总线断开：{error}");
                    return;
                }
            }

            // 指令通道：点击激活与手动刷新。
            while let Ok(command) = commands.try_recv() {
                match command {
                    Command::Activate { index, secondary } => {
                        if let Some(item) = items.get(index) {
                            activate(&mut conn, item, secondary);
                        }
                    }
                    Command::Refresh => {
                        for index in 0..items.len() {
                            request(
                                &mut conn,
                                &mut pending,
                                items.get(index),
                                true,
                            );
                        }
                    }
                }
            }

            // 快照变了才通知主线程，避免每秒一次无意义的重绘。
            let current = snapshot(&items, version);
            if current != published {
                version = version.wrapping_add(1);
                let bumped = snapshot(&items, version);
                if events.send(bumped.clone()).is_ok() {
                    published = bumped;
                }
            }
        }
    }

    fn snapshot(items: &[Item], version: u64) -> Snapshot {
        Snapshot {
            version,
            icons: items
                .iter()
                .map(|item| Icon {
                    title: item.title.clone(),
                    pixmap: item.pixmap.clone(),
                })
                .collect(),
        }
    }

    fn handle(
        conn: &mut Conn,
        items: &mut Vec<Item>,
        pending: &mut HashMap<u32, Pending>,
        next_id: &mut u64,
        message: Message,
    ) {
        match message.kind {
            METHOD_RETURN => {
                let Some(serial) = message.reply_serial else {
                    return;
                };
                let Some(kind) = pending.remove(&serial) else {
                    return;
                };
                match kind {
                    Pending::Pixmap(id) => {
                        let pixmap =
                            message.body.first().and_then(decode_pixmap);
                        if let Some(item) =
                            items.iter_mut().find(|item| item.id == id)
                        {
                            item.pixmap = pixmap;
                        }
                    }
                    Pending::Title(id) => {
                        let title = message.body.first().and_then(variant_text);
                        if let Some(item) =
                            items.iter_mut().find(|item| item.id == id)
                        {
                            if let Some(title) = title {
                                if !title.trim().is_empty() {
                                    item.title = title;
                                }
                            }
                        }
                    }
                    Pending::Owner(id) => {
                        let alive = matches!(
                            message.body.first(),
                            Some(Value::Bool(true))
                        );
                        if !alive {
                            items.retain(|item| item.id != id);
                        }
                    }
                }
            }
            ERROR => {
                let Some(serial) = message.reply_serial else {
                    return;
                };
                let Some(kind) = pending.remove(&serial) else {
                    return;
                };
                // 只有「应用已经不在」才移除条目；其余错误（应用没实现
                // Properties、属性不存在）都当作「这个图标没有图」。
                let gone = message
                    .error_name
                    .as_deref()
                    .map(|name| {
                        name.ends_with("ServiceUnknown")
                            || name.ends_with("NameHasNoOwner")
                    })
                    .unwrap_or(false);
                if let Pending::Owner(id) = kind {
                    if gone {
                        items.retain(|item| item.id != id);
                    }
                }
            }
            METHOD_CALL => {
                let path = message.path.as_deref();
                if path != Some(OBJECT) {
                    return;
                }
                let member = message.member.clone().unwrap_or_default();
                match member.as_str() {
                    "RegisterStatusNotifierItem" => {
                        let Some(value) = message.body.first() else {
                            return;
                        };
                        let Some(text) = text(value) else {
                            return;
                        };
                        reply(conn, &message, Vec::new());
                        let Some((service, path)) = split_target(&text) else {
                            return;
                        };
                        if items.len() >= MAX_ITEMS {
                            return;
                        }
                        if items.iter().any(|item| {
                            item.service == service && item.path == path
                        }) {
                            return;
                        }
                        let id = *next_id;
                        *next_id += 1;
                        items.push(Item {
                            id,
                            service: service.clone(),
                            path: path.clone(),
                            title: String::new(),
                            pixmap: None,
                        });
                        request(conn, pending, items.last(), true);
                        let mut signal = Message::signal(
                            OBJECT,
                            IFACE,
                            "StatusNotifierItemRegistered",
                        );
                        signal.body =
                            vec![Value::Str(format!("{service}{path}"))];
                        let _ = conn.send(&mut signal);
                    }
                    "RegisterStatusNotifierHost" => {
                        reply(conn, &message, Vec::new());
                        let mut signal = Message::signal(
                            OBJECT,
                            IFACE,
                            "StatusNotifierHostRegistered",
                        );
                        let _ = conn.send(&mut signal);
                    }
                    "Get" => {
                        let name = message
                            .body
                            .get(1)
                            .and_then(text)
                            .unwrap_or_default();
                        let value = property(&name, items);
                        reply(conn, &message, vec![value]);
                    }
                    "GetAll" => {
                        let mut props = Vec::new();
                        for (name, value) in all_properties(items) {
                            props.push(Value::Struct(vec![
                                Value::Str(name.to_string()),
                                Value::Variant {
                                    sig: value.signature(),
                                    value: Box::new(value),
                                },
                            ]));
                        }
                        reply(
                            conn,
                            &message,
                            vec![Value::Array {
                                elem: "{sv}".into(),
                                items: props,
                            }],
                        );
                    }
                    "Introspect" => {
                        reply(
                            conn,
                            &message,
                            vec![Value::Str(INTROSPECT.into())],
                        );
                    }
                    // 有些实现把属性也当方法调，一并应答。
                    "IsStatusNotifierHostRegistered" => {
                        reply(conn, &message, vec![Value::Bool(true)]);
                    }
                    "ProtocolVersion" => {
                        reply(conn, &message, vec![Value::I32(0)]);
                    }
                    "RegisteredStatusNotifierItems" => {
                        let value =
                            property("RegisteredStatusNotifierItems", items);
                        let inner = match value {
                            Value::Variant { value, .. } => *value,
                            other => other,
                        };
                        reply(conn, &message, vec![inner]);
                    }
                    _ => {
                        let mut failure = Message::error(
                            "org.freedesktop.DBus.Error.UnknownMethod",
                            message.serial,
                        );
                        failure.destination = message.sender.clone();
                        let _ = conn.send(&mut failure);
                    }
                }
            }
            _ => {}
        }
    }

    /// 发一批属性请求；应答由 [`handle`] 按序列号对号入座。
    ///
    /// `check_owner` 为真时额外问一次总线「这个应用还在不在」——注册时问没
    /// 意义（刚注册的一定在），定时刷新时才问，用来清掉悄悄退出的应用。
    fn request(
        conn: &mut Conn,
        pending: &mut HashMap<u32, Pending>,
        item: Option<&Item>,
        check_owner: bool,
    ) {
        let Some(item) = item else {
            return;
        };
        get(conn, pending, item, "IconPixmap", Pending::Pixmap(item.id));
        get(conn, pending, item, "Title", Pending::Title(item.id));
        if !check_owner {
            return;
        }
        let mut call = Message::method_call(
            "/org/freedesktop/DBus",
            BUS,
            "NameHasOwner",
            0,
        );
        call.destination = Some(BUS.into());
        call.body = vec![Value::Str(item.service.clone())];
        if conn.send(&mut call).is_ok() {
            pending.insert(call.serial, Pending::Owner(item.id));
        }
    }

    /// 向应用发一次 `Properties.Get`。
    fn get(
        conn: &mut Conn,
        pending: &mut HashMap<u32, Pending>,
        item: &Item,
        name: &str,
        kind: Pending,
    ) {
        let mut call = Message::method_call(&item.path, PROPS, "Get", 0);
        call.destination = Some(item.service.clone());
        call.body =
            vec![Value::Str(ITEM_IFACE.into()), Value::Str(name.into())];
        if conn.send(&mut call).is_ok() {
            pending.insert(call.serial, kind);
        }
    }

    fn activate(conn: &mut Conn, item: &Item, secondary: bool) {
        let member = match secondary {
            true => "SecondaryActivate",
            false => "Activate",
        };
        let mut call = Message::method_call(&item.path, ITEM_IFACE, member, 0);
        call.destination = Some(item.service.clone());
        call.body = vec![Value::I32(0), Value::I32(0)];
        let _ = conn.send(&mut call);
    }

    fn property(name: &str, items: &[Item]) -> Value {
        match name {
            "IsStatusNotifierHostRegistered" => Value::Variant {
                sig: "b".into(),
                value: Box::new(Value::Bool(true)),
            },
            "ProtocolVersion" => Value::Variant {
                sig: "i".into(),
                value: Box::new(Value::I32(0)),
            },
            "RegisteredStatusNotifierItems" => Value::Variant {
                sig: "as".into(),
                value: Box::new(Value::Array {
                    elem: "s".into(),
                    items: items
                        .iter()
                        .map(|item| {
                            Value::Str(format!("{}{}", item.service, item.path))
                        })
                        .collect(),
                }),
            },
            _ => Value::Variant {
                sig: "b".into(),
                value: Box::new(Value::Bool(false)),
            },
        }
    }

    fn all_properties(items: &[Item]) -> Vec<(&'static str, Value)> {
        vec![
            ("ProtocolVersion", Value::I32(0)),
            (
                "RegisteredStatusNotifierItems",
                Value::Array {
                    elem: "s".into(),
                    items: items
                        .iter()
                        .map(|item| {
                            Value::Str(format!("{}{}", item.service, item.path))
                        })
                        .collect(),
                },
            ),
            ("IsStatusNotifierHostRegistered", Value::Bool(true)),
        ]
    }

    /// `RegisterStatusNotifierItem` 的参数既可能是总线名，也可能是
    /// `总线名/对象路径`。
    fn split_target(text: &str) -> Option<(String, String)> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        match text.find('/') {
            Some(at) if at > 0 => {
                Some((text[..at].to_string(), text[at..].to_string()))
            }
            _ => Some((text.to_string(), "/StatusNotifierItem".to_string())),
        }
    }

    fn reply(conn: &mut Conn, call: &Message, body: Vec<Value>) {
        let mut message = Message::method_return(call.serial);
        message.destination = call.sender.clone();
        message.body = body;
        let _ = conn.send(&mut message);
    }

    fn text(value: &Value) -> Option<String> {
        match value {
            Value::Str(text) | Value::ObjPath(text) => Some(text.clone()),
            _ => None,
        }
    }

    fn variant_text(value: &Value) -> Option<String> {
        match value {
            Value::Variant { value, .. } => text(value),
            other => text(other),
        }
    }

    /// 从 `IconPixmap` 的应答里挑最大的一张，转成 RGBA。
    fn decode_pixmap(value: &Value) -> Option<Pixmap> {
        let inner = match value {
            Value::Variant { value, .. } => value.as_ref(),
            other => other,
        };
        let Value::Array { items, .. } = inner else {
            return None;
        };
        let mut best: Option<Pixmap> = None;
        for entry in items {
            let Value::Struct(fields) = entry else {
                continue;
            };
            let width = match fields.first() {
                Some(Value::I32(w)) if *w > 0 => *w as u32,
                _ => continue,
            };
            let height = match fields.get(1) {
                Some(Value::I32(h)) if *h > 0 => *h as u32,
                _ => continue,
            };
            let Value::Array { items: bytes, .. } = &fields[2] else {
                continue;
            };
            let raw: Vec<u8> = bytes
                .iter()
                .filter_map(|byte| match byte {
                    Value::U8(value) => Some(*value),
                    _ => None,
                })
                .collect();
            if raw.len() < (width * height * 4) as usize {
                continue;
            }
            if best
                .as_ref()
                .map(|pixmap| pixmap.width >= width)
                .unwrap_or(false)
            {
                continue;
            }
            best = Some(to_rgba(width, height, &raw));
        }
        best
    }

    /// ARGB32（网络字节序，即 A、R、G、B 四个字节）转 RGBA。
    fn to_rgba(width: u32, height: u32, raw: &[u8]) -> Pixmap {
        let scale = (MAX_PIXMAP as f32 / width.max(height) as f32).min(1.0);
        let out_w = ((width as f32 * scale).round() as u32).max(1);
        let out_h = ((height as f32 * scale).round() as u32).max(1);
        let mut rgba = Vec::with_capacity((out_w * out_h * 4) as usize);
        for y in 0..out_h {
            let src_y = (y * height / out_h).min(height - 1);
            for x in 0..out_w {
                let src_x = (x * width / out_w).min(width - 1);
                let at = ((src_y * width + src_x) * 4) as usize;
                rgba.extend_from_slice(&[
                    raw[at + 1],
                    raw[at + 2],
                    raw[at + 3],
                    raw[at],
                ]);
            }
        }
        Pixmap {
            width: out_w,
            height: out_h,
            rgba,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn target_splits_into_service_and_path() {
            assert_eq!(
                split_target("org.kde.StatusNotifierItem-1234-1"),
                Some((
                    "org.kde.StatusNotifierItem-1234-1".into(),
                    "/StatusNotifierItem".into()
                ))
            );
            assert_eq!(
                split_target(":1.42/org/example/Tray"),
                Some((":1.42".into(), "/org/example/Tray".into()))
            );
            assert_eq!(split_target(""), None);
        }

        #[test]
        fn argb_bytes_become_rgba() {
            let raw = vec![255, 10, 20, 30, 0, 1, 2, 3];
            let pixmap = to_rgba(2, 1, &raw);
            assert_eq!(pixmap.width, 2);
            assert_eq!(pixmap.height, 1);
            assert_eq!(&pixmap.rgba[0..4], &[10, 20, 30, 255]);
            assert_eq!(&pixmap.rgba[4..8], &[1, 2, 3, 0]);
        }

        #[test]
        fn oversized_pixmaps_are_scaled_down() {
            let raw = vec![255u8; 128 * 128 * 4];
            let pixmap = to_rgba(128, 128, &raw);
            assert_eq!(pixmap.width, MAX_PIXMAP);
            assert_eq!(pixmap.height, MAX_PIXMAP);
            assert_eq!(
                pixmap.rgba.len(),
                (MAX_PIXMAP * MAX_PIXMAP * 4) as usize
            );
        }
    }
}
