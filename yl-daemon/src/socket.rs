//! `yld` 的 Unix Socket 服务端。
//!
//! 监听放在独立线程，主线程继续跑 Wayland 事件循环；两边只通过通道交换
//! 「请求 + 一个应答通道」。这样主线程拿到请求时手里握着应答通道，处理完
//! 直接回填，监听线程再把应答写回客户端——全程不需要锁，也不会让 `yl`
//! 的同步调用被 Wayland 事件阻塞。

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

use yl_ipc::transport::Server;
use yl_ipc::{decode_request, IpcError, Request, Response};

/// 一条待处理请求及其应答通道。
pub struct Incoming {
    pub request: Request,
    pub reply: Sender<Response>,
}

/// 在 `yld` 的标准路径上启动监听，返回请求队列。
///
/// 绑定失败直接上报：一个拿不到 socket 的守护对用户毫无用处（`yl` 的所有
/// 命令都会失败），而且第二个实例继续跑会重复接管壁纸与 gamma，必须当场
/// 退出让用户看到原因。
pub fn spawn() -> Result<Receiver<Incoming>, IpcError> {
    let server = Server::bind_yld()?;
    let (tx, rx) = channel();
    thread::spawn(move || serve(server, tx));
    Ok(rx)
}

/// 监听线程主体：一次连接处理一条请求。
fn serve(server: Server, tx: Sender<Incoming>) {
    loop {
        let mut client = match server.accept() {
            Ok(client) => client,
            Err(error) => {
                eprintln!("yld: accept 失败：{error}");
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };

        let line = match client.read_line() {
            Ok(line) => line,
            Err(_) => continue,
        };
        if line.trim().is_empty() {
            continue;
        }

        let request = match decode_request(line.trim()) {
            Ok(request) => request,
            Err(error) => {
                let _ = client.reply(&Response::Error {
                    message: error.to_string(),
                });
                continue;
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
        if let Ok(response) = reply_rx.recv() {
            let _ = client.reply(&response);
        }
    }
}
