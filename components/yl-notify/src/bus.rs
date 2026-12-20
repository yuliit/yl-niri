//! `org.freedesktop.Notifications` 服务端。
//!
//! 总线读写在独立线程里跑，主线程只通过两条 `mpsc` 交换事件与指令：
//! - 事件：收到了新的 `Notify`，或者被要求关闭某条通知
//! - 指令：某条通知已经从界面上消失，需要广播 `NotificationClosed`
//!
//! 这样通知排版与 Wayland 事件循环完全不用关心 D-Bus 的阻塞读。

/// 服务端发回的事件。
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Notify {
        id: u32,
        app: String,
        title: String,
        body: String,
        replaces: u32,
        /// 原样保留 `expire_timeout`：-1 表示用服务端默认值，0 表示永不超时。
        timeout: i32,
    },
    Close {
        id: u32,
    },
}

mod imp {
    use std::io::Write;
    use std::os::unix::io::{AsRawFd, RawFd};
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::thread;

    use yl_dbus::conn::{Conn, Failure};
    use yl_dbus::message::{Message, METHOD_CALL};
    use yl_dbus::wire::Value;

    use super::Event;

    /// 服务名，同时也是对象路径与接口名。
    pub(super) const SERVICE: &str = "org.freedesktop.Notifications";
    pub(super) const OBJECT: &str = "/org/freedesktop/Notifications";

    /// 自省 XML：只声明实际实现的方法与两个信号。
    const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="GetCapabilities">
      <arg name="capabilities" type="as" direction="out"/>
    </method>
    <method name="Notify">
      <arg name="app_name" type="s" direction="in"/>
      <arg name="replaces_id" type="u" direction="in"/>
      <arg name="app_icon" type="s" direction="in"/>
      <arg name="summary" type="s" direction="in"/>
      <arg name="body" type="s" direction="in"/>
      <arg name="actions" type="as" direction="in"/>
      <arg name="hints" type="a{sv}" direction="in"/>
      <arg name="expire_timeout" type="i" direction="in"/>
      <arg name="id" type="u" direction="out"/>
    </method>
    <method name="CloseNotification">
      <arg name="id" type="u" direction="in"/>
    </method>
    <method name="GetServerInformation">
      <arg name="name" type="s" direction="out"/>
      <arg name="vendor" type="s" direction="out"/>
      <arg name="version" type="s" direction="out"/>
      <arg name="spec_version" type="s" direction="out"/>
    </method>
    <signal name="NotificationClosed">
      <arg name="id" type="u"/>
      <arg name="reason" type="u"/>
    </signal>
    <signal name="ActionInvoked">
      <arg name="id" type="u"/>
      <arg name="action_key" type="s"/>
    </signal>
  </interface>
</node>"#;

    /// 主线程发给总线线程的指令。
    enum Command {
        Closed { id: u32, reason: u32 },
    }

    /// 通知服务句柄。
    pub struct Bus {
        events: Receiver<Event>,
        commands: Sender<Command>,
        /// 唤醒管道读端。没有它，总线来了通知也只能等主循环兜底超时才发现，
        /// 于是主循环不得不长期按固定节拍空转。有它就能一直阻塞到真有事件。
        wake: Option<UnixStream>,
    }

    impl Bus {
        /// 拉起总线线程；失败时返回一个永远没有事件的句柄，界面照常显示。
        pub fn spawn() -> Self {
            let (event_tx, events) = mpsc::channel();
            let (commands, command_rx) = mpsc::channel();
            let (reader, writer) = match UnixStream::pair() {
                Ok(pair) => (Some(pair.0), Some(pair.1)),
                Err(error) => {
                    eprintln!("[yl-notify] 唤醒管道创建失败：{error}");
                    (None, None)
                }
            };
            // 读端非阻塞：主循环清空管道时不能被卡住。
            if let Some(reader) = reader.as_ref() {
                let _ = reader.set_nonblocking(true);
            }
            let spawned = thread::Builder::new()
                .name("yl-notify-bus".into())
                .spawn(move || serve(event_tx, command_rx, writer));
            match spawned {
                Ok(_) => Self {
                    events,
                    commands,
                    wake: reader,
                },
                Err(error) => {
                    eprintln!("[yl-notify] 启动总线线程失败：{error}");
                    Self {
                        events,
                        commands,
                        wake: None,
                    }
                }
            }
        }

        /// 唤醒 fd：主循环把它并进 Wayland 的 `poll`，通知一到就立刻醒来。
        pub fn wake_fd(&self) -> Option<RawFd> {
            self.wake.as_ref().map(|wake| wake.as_raw_fd())
        }

        /// 取出全部待处理事件。
        pub fn poll(&self) -> Vec<Event> {
            self.events.try_iter().collect()
        }

        /// 告知客户端某条通知已关闭，`reason` 见规范。
        pub fn closed(&self, id: u32, reason: u32) {
            let _ = self.commands.send(Command::Closed { id, reason });
        }
    }

    fn serve(
        events: Sender<Event>,
        commands: Receiver<Command>,
        mut wake: Option<UnixStream>,
    ) {
        let mut conn = match Conn::connect_session() {
            Ok(conn) => conn,
            Err(error) => {
                eprintln!("[yl-notify] 连接会话总线失败：{error}");
                return;
            }
        };
        if let Err(error) = conn.request_name(SERVICE) {
            eprintln!("[yl-notify] 接管 {SERVICE} 失败：{error}");
            return;
        }
        eprintln!("[yl-notify] 已接管 {SERVICE}");

        let mut next_id: u32 = 0;
        loop {
            match conn.recv() {
                Ok(message) => {
                    if handle(&mut conn, &events, &mut next_id, message) {
                        // 只有真往主线程投递了事件才唤醒：别让每条
                        // GetCapabilities 都把主循环叫醒一次。
                        if let Some(wake) = wake.as_mut() {
                            let _ = wake.write_all(&[1]);
                        }
                    }
                }
                Err(Failure::Timeout) => {}
                Err(Failure::Closed(error)) => {
                    eprintln!("[yl-notify] 会话总线断开：{error}");
                    return;
                }
            }
            while let Ok(Command::Closed { id, reason }) = commands.try_recv() {
                let _ = signal_closed(&mut conn, id, reason);
            }
        }
    }

    /// 返回是否往主线程投递了事件。
    fn handle(
        conn: &mut Conn,
        events: &Sender<Event>,
        next_id: &mut u32,
        message: Message,
    ) -> bool {
        // 接口字段在规范里是可选的，因此只按对象路径过滤
        if message.kind != METHOD_CALL
            || message.path.as_deref() != Some(OBJECT)
        {
            return false;
        }
        let Some(member) = message.member.clone() else {
            return false;
        };
        match member.as_str() {
            "Notify" => match parse_notify(&message.body) {
                Some((app, replaces, title, body, timeout)) => {
                    *next_id = next_id.wrapping_add(1).max(1);
                    let id = *next_id;
                    reply(conn, &message, vec![Value::U32(id)]);
                    let _ = events.send(Event::Notify {
                        id,
                        app,
                        title,
                        body,
                        replaces,
                        timeout,
                    });
                    true
                }
                None => {
                    reply_error(conn, &message, "Notify 参数不完整");
                    false
                }
            },
            "CloseNotification" => {
                let id = match message.body.first() {
                    Some(Value::U32(id)) => *id,
                    _ => {
                        reply_error(
                            conn,
                            &message,
                            "CloseNotification 缺少 id",
                        );
                        return false;
                    }
                };
                reply(conn, &message, Vec::new());
                let _ = events.send(Event::Close { id });
                true
            }
            "GetCapabilities" => {
                // 只声明 body：卡片里没有按钮，不消费 actions
                let capabilities = Value::Array {
                    elem: "s".into(),
                    items: vec![Value::Str("body".into())],
                };
                reply(conn, &message, vec![capabilities]);
                false
            }
            "GetServerInformation" => {
                reply(
                    conn,
                    &message,
                    vec![
                        Value::Str("yl-notify".into()),
                        Value::Str("yl-niri".into()),
                        Value::Str(env!("CARGO_PKG_VERSION").into()),
                        Value::Str("1.2".into()),
                    ],
                );
                false
            }
            "Introspect" => {
                reply(conn, &message, vec![Value::Str(INTROSPECT.into())]);
                false
            }
            _ => {
                let mut failure = Message::error(
                    "org.freedesktop.DBus.Error.UnknownMethod",
                    message.serial,
                );
                failure.destination = message.sender.clone();
                let _ = conn.send(&mut failure);
                false
            }
        }
    }

    fn reply(conn: &mut Conn, call: &Message, body: Vec<Value>) {
        let mut message = Message::method_return(call.serial);
        message.destination = call.sender.clone();
        message.body = body;
        let _ = conn.send(&mut message);
    }

    fn reply_error(conn: &mut Conn, call: &Message, text: &str) {
        let mut message = Message::error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            call.serial,
        );
        message.destination = call.sender.clone();
        message.body = vec![Value::Str(text.to_string())];
        let _ = conn.send(&mut message);
    }

    fn signal_closed(
        conn: &mut Conn,
        id: u32,
        reason: u32,
    ) -> Result<(), String> {
        let mut message =
            Message::signal(OBJECT, SERVICE, "NotificationClosed");
        message.body = vec![Value::U32(id), Value::U32(reason)];
        conn.send(&mut message)
    }

    /// 解析 `Notify` 的 `susssasa{sv}i` 参数。
    ///
    /// 图标名、actions、hints 都不参与排版，但要按下标取到正确位置。
    fn parse_notify(
        body: &[Value],
    ) -> Option<(String, u32, String, String, i32)> {
        let app = text(body.first()?)?;
        let replaces = match body.get(1)? {
            Value::U32(id) => *id,
            _ => return None,
        };
        let title = text(body.get(3)?)?;
        let message = text(body.get(4)?)?;
        let timeout = match body.get(7)? {
            Value::I32(ms) => *ms,
            _ => return None,
        };
        Some((app, replaces, title, message, timeout))
    }

    fn text(value: &Value) -> Option<String> {
        match value {
            Value::Str(text) => Some(text.clone()),
            _ => None,
        }
    }
}

pub use imp::Bus;

#[cfg(test)]
mod tests {
    #[test]
    fn service_names_are_standard() {
        assert_eq!(super::imp::SERVICE, "org.freedesktop.Notifications");
        assert_eq!(super::imp::OBJECT, "/org/freedesktop/Notifications");
    }
}
