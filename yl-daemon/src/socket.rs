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
use yl_ipc::{decode_request, Request, Response};

/// 一条待处理请求及其应答通道。
pub struct Incoming {
    pub request: Request,
    pub reply: Sender<Response>,
}

/// 在 `yld` 的标准路径上启动监听，返回请求队列。
///
/// 绑定失败时只打印原因并返回空队列：守护仍能正常画壁纸，只是 `yl` 的命令
/// 会报「未运行」。
pub fn spawn() -> Receiver<Incoming> {
    let (tx, rx) = channel();
    match Server::bind_yld() {
        Ok(server) => {
            thread::spawn(move || serve(server, tx));
        }
        Err(error) => {
            eprintln!("yld: 绑定 {} 失败：{error}", yl_ipc::yld_socket_path().display());
        }
    }
    rx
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
        if tx.send(Incoming { request, reply: reply_tx }).is_err() {
            return;
        }
        if let Ok(response) = reply_rx.recv() {
            let _ = client.reply(&response);
        }
    }
}