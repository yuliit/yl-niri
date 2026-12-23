//! 跨线程唤醒用的自管道。
//!
//! 组件的主循环阻塞在 Wayland 的 `poll` 上，后台线程（niri 事件流、IPC 监听、
//! D-Bus 总线、守护请求）有了新数据要立刻把它叫醒：拿一根 `UnixStream` 管道，
//! 读端并进 `poll`，写端交给后台线程，写一个字节就够了。
//!
//! 读端必须非阻塞，否则「唤醒后清空管道」会反过来把主循环卡住——四处监听器
//! 曾各写一遍这段创建逻辑，漏掉非阻塞就变成偶发卡死。这里只留一份。

use std::io;
use std::os::unix::net::UnixStream;

/// 创建一对唤醒管道，读端已设为非阻塞。
///
/// 读端并进 `poll` 等待可读，写端随事件一起交给后台线程；`poll` 醒来后把读端
/// 读到空即可（非阻塞下会立刻返回 `WouldBlock`）。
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
