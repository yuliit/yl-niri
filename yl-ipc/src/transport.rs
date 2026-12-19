//! Unix Socket 传输层。
//!
//! 只提供最朴素的「一行 JSON 请求 / 一行 JSON 应答」语义，不引入异步运行时，
//! 让 `yld` 与各组件可以用最简单的线程模型接上。
//!
//! 仅 Linux（niri + Wayland）是一等目标；其他平台留一个只会报
//! [`IpcError::NotRunning`] 的桩实现，保证 workspace 在开发机上能编译、能跑测试。

#[cfg(unix)]
pub use unix_impl::{
    dismiss, send_component, send_component_now, send_request, Client,
    Listener, Server,
};

#[cfg(not(unix))]
pub use stub_impl::{
    dismiss, send_component, send_component_now, send_request, Client,
    Listener, Server,
};

#[cfg(unix)]
mod unix_impl {
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::super::{
        decode_component_response, decode_response, encode_component_request,
        encode_request, Component, ComponentRequest, ComponentResponse,
        IpcError, Request, Response,
    };

    /// 写请求的上限：只是把一个 JSON 行塞进 socket，5 秒足够。
    const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

    /// 等应答的上限。
    ///
    /// 对端进程可能活着、但主循环卡在一条外部命令上（读剪贴板、等
    /// NetworkManager）。没有上限时客户端会陪着它一起卡死——面板和状态栏
    /// 都是在自己的主循环里发请求的，卡在这里等于整个界面冻住。宁可超时报
    /// 「守护不可达」，也不要无限等待。
    const READ_TIMEOUT: Duration = Duration::from_secs(30);

    /// 单行传输的客户端句柄。
    ///
    /// 读端用 `BufReader` 持有，避免每次调用都新建缓冲而丢失预读数据。
    pub struct Client {
        reader: BufReader<UnixStream>,
        writer: UnixStream,
    }

    impl Client {
        fn new(stream: UnixStream) -> Result<Self, IpcError> {
            let writer = stream.try_clone()?;
            Ok(Self {
                reader: BufReader::new(stream),
                writer,
            })
        }

        /// 读取一行（阻塞）。
        pub fn read_line(&mut self) -> Result<String, IpcError> {
            let mut line = String::new();
            self.reader.read_line(&mut line)?;
            Ok(line)
        }

        /// 写入一行并补换行符。
        pub fn write_line(&mut self, line: &str) -> Result<(), IpcError> {
            self.writer.write_all(line.as_bytes())?;
            if !line.ends_with('\n') {
                self.writer.write_all(b"\n")?;
            }
            self.writer.flush()?;
            Ok(())
        }

        /// 应答 `yld` 侧请求。
        pub fn reply(&mut self, response: &Response) -> Result<(), IpcError> {
            let line = super::super::encode_response(response)?;
            self.write_line(&line)
        }

        /// 应答组件指令。
        pub fn reply_component(
            &mut self,
            response: &ComponentResponse,
        ) -> Result<(), IpcError> {
            let line = super::super::encode_component_response(response)?;
            self.write_line(&line)
        }
    }

    /// Socket 服务端。
    pub struct Server {
        listener: UnixListener,
        path: PathBuf,
    }

    impl Server {
        /// 绑定路径；父目录自动创建，残留文件自动清理。
        ///
        /// 清理前先试探连接：正在运行的实例持有的是同一个路径上的 socket，
        /// 无条件删除会让它的监听变成「文件已消失」的死连接，此后所有客户端
        /// 都拿到 `Connection refused`，只能重启那个进程。
        pub fn bind(path: &Path) -> Result<Self, IpcError> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if UnixStream::connect(path).is_ok() {
                return Err(IpcError::AlreadyRunning(
                    path.display().to_string(),
                ));
            }
            let _ = std::fs::remove_file(path);
            let listener = UnixListener::bind(path)?;
            Ok(Self {
                listener,
                path: path.to_path_buf(),
            })
        }

        /// 绑定 `yld` 的标准路径。
        pub fn bind_yld() -> Result<Self, IpcError> {
            Self::bind(&super::super::yld_socket_path())
        }

        /// 绑定某个组件的标准路径。
        pub fn bind_component(component: Component) -> Result<Self, IpcError> {
            Self::bind(&component.socket_path())
        }

        /// 阻塞等待一个连接。
        pub fn accept(&self) -> Result<Client, IpcError> {
            let (stream, _) = self.listener.accept()?;
            // 客户端连上却不发数据，监听线程会钉在读端上，此后所有指令都进
            // 不来——那正是「组件再也叫不出来」的样子。给它一个上限。
            let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
            let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
            Client::new(stream)
        }

        /// 该服务端监听的路径。
        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    /// 组件侧的后台监听器。
    ///
    /// 每个常驻组件在自己的标准路径上起一条线程收指令，主循环用
    /// [`Listener::poll`] 非阻塞取走消息，因此不必把 Wayland 事件循环拆开。
    /// 应答由监听线程直接发出：`Ping` 回 `Pong`，其余指令入队后回 `Ok`。
    pub struct Listener {
        rx: mpsc::Receiver<ComponentRequest>,
        /// 唤醒管道读端：监听线程收到指令后写一个字节，主循环据此立刻醒来。
        wake: Option<UnixStream>,
    }

    impl Listener {
        /// 在 `component` 的标准路径上开始监听。
        ///
        /// 绑定失败时打印原因并返回空监听器，组件仍能正常显示，只是无法热重载。
        pub fn spawn(component: Component) -> Self {
            let (tx, rx) = mpsc::channel();
            let mut wake = None;
            match UnixStream::pair() {
                Ok((reader, writer)) => {
                    // 读端必须非阻塞，否则唤醒后清空管道会卡住主循环。
                    let _ = reader.set_nonblocking(true);
                    match Server::bind_component(component) {
                        Ok(server) => {
                            std::thread::spawn(move || {
                                serve(server, tx, writer)
                            });
                            wake = Some(reader);
                        }
                        Err(error) => {
                            eprintln!(
                                "[yl-ipc] {} 监听失败：{error}",
                                component.socket_name()
                            );
                        }
                    }
                }
                Err(error) => {
                    eprintln!("[yl-ipc] 唤醒管道创建失败：{error}");
                }
            }
            Self { rx, wake }
        }

        /// 取出本轮收到的全部指令，队列空时立即返回。
        pub fn poll(&self) -> Vec<ComponentRequest> {
            let mut requests = Vec::new();
            while let Ok(request) = self.rx.try_recv() {
                requests.push(request);
            }
            requests
        }

        /// 唤醒 fd：交给 Wayland 事件循环的 `poll`，指令一到就返回。
        ///
        /// 没有它，组件静止时会一直阻塞到下一个时钟跳变，热重载要等几十秒。
        pub fn wake_fd(&self) -> Option<i32> {
            self.wake.as_ref().map(|wake| wake.as_raw_fd())
        }

        /// 是否真的拿到了标准路径的监听权。
        ///
        /// 同一条路径上已有实例时绑定会失败，这时本进程只是「第二个窗口」，
        /// 该把指令转交给常驻的那个再退出，而不是再开一层浮层。
        pub fn listening(&self) -> bool {
            self.wake.is_some()
        }
    }

    /// 监听线程主体：只做 `accept`，每条连接交给独立线程。
    ///
    /// 串行处理时，一个连上却不发数据的客户端会把监听线程钉在读端上，
    /// 此后所有指令都进不来——表现就是「组件再也叫不出来」。连接各自独立
    /// 后，监听线程永远只做 `accept`。
    fn serve(
        server: Server,
        tx: mpsc::Sender<ComponentRequest>,
        wake: UnixStream,
    ) {
        loop {
            let mut client = match server.accept() {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("[yl-ipc] accept 失败：{error}");
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            };
            let tx = tx.clone();
            let mut wake = match wake.try_clone() {
                Ok(wake) => wake,
                Err(error) => {
                    eprintln!("[yl-ipc] 唤醒管道复制失败：{error}");
                    continue;
                }
            };
            std::thread::spawn(move || {
                let response = handle(&mut client, &tx, &mut wake);
                let _ = client.reply_component(&response);
            });
        }
    }

    fn handle(
        client: &mut Client,
        tx: &mpsc::Sender<ComponentRequest>,
        wake: &mut UnixStream,
    ) -> ComponentResponse {
        let line = match client.read_line() {
            Ok(line) => line,
            Err(error) => {
                return ComponentResponse::Error {
                    message: error.to_string(),
                }
            }
        };
        match super::super::decode_component_request(line.trim()) {
            Ok(ComponentRequest::Ping) => ComponentResponse::Pong,
            Ok(request) => match tx.send(request) {
                Ok(()) => {
                    // 写入一个字节唤醒主循环；管道满了也无所谓，
                    // 里面还有未消费的唤醒信号。
                    let _ = wake.write_all(b"\0");
                    ComponentResponse::Ok
                }
                Err(error) => ComponentResponse::Error {
                    message: error.to_string(),
                },
            },
            Err(error) => ComponentResponse::Error {
                message: error.to_string(),
            },
        }
    }

    fn roundtrip(path: &Path, line: &str) -> Result<String, IpcError> {
        let mut stream = UnixStream::connect(path).map_err(|e| {
            IpcError::NotRunning(format!("{}: {e}", path.display()))
        })?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        stream.set_read_timeout(Some(READ_TIMEOUT))?;
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        reader.read_line(&mut reply)?;
        Ok(reply)
    }

    /// 发送请求给 `yld` 并等待应答。
    pub fn send_request(request: &Request) -> Result<Response, IpcError> {
        let line = encode_request(request)?;
        let reply = roundtrip(&super::super::yld_socket_path(), &line)?;
        decode_response(&reply)
    }

    /// 发送指令给某个常驻组件。
    pub fn send_component(
        component: Component,
        request: &ComponentRequest,
    ) -> Result<ComponentResponse, IpcError> {
        let line = encode_component_request(request)?;
        let reply = roundtrip(&component.socket_path(), &line)?;
        decode_component_response(&reply)
    }

    /// 请另一个组件收起它的弹层：单向发送，不等应答。
    ///
    /// 弹层之间没有共享状态，谁弹出就顺手请对方收起：两个独占键盘的浮层
    /// 叠在一起时，后弹出的那个反而可能拿不到焦点，看起来像「点了没反应」。
    /// 放到独立线程里发——主循环不该为了一个收尾动作停下来；对方没在跑时
    /// 连接会立刻失败，当作无事发生。
    pub fn dismiss(component: Component) {
        std::thread::spawn(move || {
            let _ = send_component_now(component, &ComponentRequest::Hide);
        });
    }

    /// 单向发送指令：写完就关，不等应答。
    ///
    /// `Show` / `Hide` / `Reload` / `Quit` 这类一次性指令没有调用方会用到的
    /// 返回值，等应答只是白等：对端主循环若恰好卡在一条外部命令上，调用方
    /// 最多要陪它等满 [`READ_TIMEOUT`]。写完立刻关闭，对端把 `Ok` 写进一个
    /// 已经关掉的连接也无所谓——监听线程本就忽略这个错误。
    ///
    /// 返回值只反映「有没有把请求送进 socket」：连不上说明组件没在跑，
    /// 调用方据此决定要不要自己拉起。
    pub fn send_component_now(
        component: Component,
        request: &ComponentRequest,
    ) -> Result<(), IpcError> {
        let line = encode_component_request(request)?;
        let path = component.socket_path();
        let mut stream = UnixStream::connect(&path).map_err(|error| {
            IpcError::NotRunning(format!("{}: {error}", path.display()))
        })?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        stream.write_all(line.as_bytes())?;
        stream.write_all(b"\n")?;
        stream.flush()?;
        Ok(())
    }
}

/// 非 Unix 平台（开发机）的桩实现：所有传输尝试都明确报「守护进程未运行」。
#[cfg(not(unix))]
mod stub_impl {
    use std::path::{Path, PathBuf};

    use super::super::{
        Component, ComponentRequest, ComponentResponse, IpcError, Request,
        Response,
    };

    fn unavailable(what: &str) -> IpcError {
        IpcError::NotRunning(format!("{what}：当前平台不支持 Unix Socket"))
    }

    pub struct Client {
        _marker: (),
    }

    impl Client {
        pub fn read_line(&mut self) -> Result<String, IpcError> {
            Err(unavailable("read_line"))
        }

        pub fn write_line(&mut self, _line: &str) -> Result<(), IpcError> {
            Err(unavailable("write_line"))
        }

        pub fn reply(&mut self, _response: &Response) -> Result<(), IpcError> {
            Err(unavailable("reply"))
        }

        pub fn reply_component(
            &mut self,
            _response: &ComponentResponse,
        ) -> Result<(), IpcError> {
            Err(unavailable("reply_component"))
        }
    }

    pub struct Server {
        path: PathBuf,
    }

    impl Server {
        pub fn bind(path: &Path) -> Result<Self, IpcError> {
            Err(unavailable(&format!("bind {}", path.display())))
        }

        pub fn bind_yld() -> Result<Self, IpcError> {
            Err(unavailable("bind_yld"))
        }

        pub fn bind_component(component: Component) -> Result<Self, IpcError> {
            Err(unavailable(component.socket_name()))
        }

        pub fn accept(&self) -> Result<Client, IpcError> {
            Err(unavailable("accept"))
        }

        pub fn path(&self) -> &Path {
            &self.path
        }
    }

    pub struct Listener {
        _marker: (),
    }

    impl Listener {
        pub fn wake_fd(&self) -> Option<i32> {
            None
        }

        pub fn listening(&self) -> bool {
            false
        }

        /// 桩实现不监听，组件照常显示，只是没有热重载。
        pub fn spawn(component: Component) -> Self {
            eprintln!(
                "[yl-ipc] {} 在非 Unix 平台不可用，已跳过监听",
                component.socket_name()
            );
            Self { _marker: () }
        }

        pub fn poll(&self) -> Vec<ComponentRequest> {
            Vec::new()
        }
    }

    pub fn send_request(_request: &Request) -> Result<Response, IpcError> {
        Err(unavailable("send_request"))
    }

    pub fn send_component(
        component: Component,
        _request: &ComponentRequest,
    ) -> Result<ComponentResponse, IpcError> {
        Err(unavailable(component.socket_name()))
    }

    /// 桩实现下没有可通知的对端，直接当作没人要收。
    pub fn dismiss(_component: Component) {}

    pub fn send_component_now(
        component: Component,
        _request: &ComponentRequest,
    ) -> Result<(), IpcError> {
        Err(unavailable(component.socket_name()))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::Server;
    use crate::IpcError;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("yl-ipc-test-{}-{tag}.sock", std::process::id()))
    }

    #[test]
    fn bind_refuses_live_listener() {
        let path = temp_path("live");
        let server = Server::bind(&path).expect("首次绑定应成功");
        match Server::bind(&path) {
            Err(IpcError::AlreadyRunning(_)) => {}
            Err(other) => panic!("应识别为已有实例，实际错误：{other}"),
            Ok(_) => panic!("不应在已有实例存活时绑定成功"),
        }
        UnixStream::connect(&path).expect("首个实例应仍可连接");
        drop(server);
        assert!(!path.exists(), "析构后应清掉 socket 文件");
    }

    #[test]
    fn bind_cleans_stale_socket() {
        let path = temp_path("stale");
        std::fs::write(&path, b"stale").expect("写入残留文件");
        let server = Server::bind(&path).expect("残留文件应被清理后重新绑定");
        assert_eq!(server.path(), path.as_path());
    }

    #[test]
    fn one_shot_write_survives_immediate_close() {
        use std::io::Write;

        // `send_component_now` 的关键假设：写完立刻关掉连接，对端仍然能读到
        // 完整的一行。这条不成立时，单向指令会随机丢失。
        let path = temp_path("oneshot");
        let server = Server::bind(&path).expect("绑定应成功");
        let receiver = std::thread::spawn(move || {
            let mut client = server.accept().expect("应能接受连接");
            client.read_line().expect("应读到一行").trim().to_string()
        });

        let mut stream = UnixStream::connect(&path).expect("应能连接");
        stream
            .write_all(b"{\"kind\":\"hide\"}\n")
            .expect("写入应成功");
        stream.flush().expect("刷新应成功");
        drop(stream);

        assert_eq!(
            receiver.join().expect("读取线程不应崩溃"),
            "{\"kind\":\"hide\"}"
        );
    }
}
