//! 跨线程唤醒用的自管道。
//!
//! 组件主循环阻塞在 Wayland 的 `poll` 上，后台线程（niri 事件流、IPC 监听、动画定时器）
//! 需让主循环立即醒来时，向管道写入一个字节即可。

use std::io;
use std::os::unix::net::UnixStream;

/// 创建一对唤醒管道，读端已设为非阻塞。
pub fn pair() -> io::Result<(UnixStream, UnixStream)> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    Ok((reader, writer))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::pair;

    #[test]
    fn reader_is_nonblocking_and_wakes_on_write() {
        use std::io::Write;

        let (mut reader, mut writer) = pair().expect("建管道");
        assert!(
            reader.read(&mut [0u8; 8]).is_err(),
            "空管道上非阻塞读应立即返回错误而不是阻塞"
        );

        writer.write_all(b"x").expect("写唤醒字节");
        assert!(reader.read(&mut [0u8; 8]).is_ok(), "写入后读端应可读");
    }
}
