//! `yld` 的 Unix Socket 服务端。
//!
//! 监听放在独立线程，主线程继续跑 Wayland 事件循环，两者只通过请求队列与唤醒管道交接。

use std::io::Write;
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use yl_ipc::transport::{Client, Server};
use yl_ipc::{decode_request, IpcError, Request, Response};

/// 一条待处理请求及其应答通道。
pub struct Incoming {
    pub request: Request,
    pub reply: Sender<Response>,
}

/// 等主循环回填应答的上限。
const REPLY_WAIT_SECS: u64 = 60;

/// 请求队列与它的唤醒管道。
///
/// 唤醒管道让主循环在空闲时能一直阻塞，否则「有没有新请求」只能靠固定节拍轮询。
pub struct Requests {
    receiver: Receiver<Incoming>,
    /// 读端非阻塞，主循环清空时不会被卡住。
    wake: Option<UnixStream>,
}

impl Requests {
    /// 取一条待处理请求，队列空时立即返回。
    pub fn try_recv(&self) -> Result<Incoming, TryRecvError> {
        self.receiver.try_recv()
    }

    /// 唤醒 fd：主循环把它并进 Wayland 的 `poll`，请求一到就立刻醒来。
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake.as_ref().map(|wake| wake.as_raw_fd())
    }
}

/// 在 `yld` 的标准路径上启动监听，返回请求队列。
///
/// 路径已被占用说明已有实例在跑：此时不带 `--socket` 的命令都会失败，
/// 且第二个实例会重复接管壁纸与 gamma，因此必须当场退出。
pub fn spawn() -> Result<Requests, IpcError> {
    let server = Server::bind_yld()?;
    let (tx, receiver) = channel();
    let (reader, writer) = match yl_core::wake::pair() {
        Ok((reader, writer)) => (Some(reader), Some(writer)),
        Err(error) => {
            eprintln!("yld: 唤醒管道创建失败：{error}");
            (None, None)
        }
    };
    thread::spawn(move || serve(server, tx, writer));
    Ok(Requests {
        receiver,
        wake: reader,
    })
}

/// 监听线程主体：只做 `accept`，每条连接交给独立线程处理。
fn serve(server: Server, tx: Sender<Incoming>, wake: Option<UnixStream>) {
    loop {
        let client = match server.accept() {
            Ok(client) => client,
            Err(error) => {
                eprintln!("yld: accept 失败：{error}");
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let tx = tx.clone();
        // 每条连接线程各拿一份写端：请求投进队列后由它负责叫醒主循环。
        let wake = wake.as_ref().and_then(|wake| wake.try_clone().ok());
        thread::spawn(move || handle(client, tx, wake));
    }
}

/// 处理一条连接：读请求、交给主循环、把应答写回去。
fn handle(
    mut client: Client,
    tx: Sender<Incoming>,
    mut wake: Option<UnixStream>,
) {
    let line = match client.read_line() {
        Ok(line) => line,
        Err(_) => return,
    };
    if line.trim().is_empty() {
        return;
    }

    let request = match decode_request(line.trim()) {
        Ok(request) => request,
        Err(error) => {
            let _ = client.reply(&Response::Error {
                message: error.to_string(),
            });
            return;
        }
    };

    let (reply_tx, reply_rx) = channel();
    if tx
        .send(Incoming {
            request,
            reply: reply_tx,
        })
        .is_err()
    {
        return;
    }
    if let Some(wake) = wake.as_mut() {
        let _ = wake.write_all(&[1]);
    }
    if let Ok(response) =
        reply_rx.recv_timeout(Duration::from_secs(REPLY_WAIT_SECS))
    {
        let _ = client.reply(&response);
    }
}
