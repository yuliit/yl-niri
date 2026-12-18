//! PTY 与子进程管理。
//!
//! 用 `openpty` + `fork` + `execvp` 起一个真正会分配 tty 的子进程，这样
//! `vim`、`htop`、`sudo` 这些需要「我是终端」的程序才能正常工作。
//!
//! 读和写分在两个线程：读线程阻塞在 `poll` 上，读到数据就往唤醒管道写一个
//! 字节；主线程同时等 Wayland 与唤醒管道，因此输出是「来多少画多少」，
//! 不需要靠固定频率轮询去凑延迟。写入留在主线程，避免键盘输入经过队列后
//! 与光标位置不同步。

use std::ffi::CString;
use std::io;
use std::os::unix::io::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// 子进程终端环境。
pub struct Pty {
    master: RawFd,
    pid: libc::pid_t,
    /// 写不进去的字节（PTY 缓冲满时暂存，下一轮继续）。
    pending: Vec<u8>,
}

impl Pty {
    /// 起一个子进程并接上 PTY。
    pub fn spawn(
        program: &str,
        args: &[String],
        cols: usize,
        rows: usize,
    ) -> io::Result<Self> {
        let cprogram = CString::new(program).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "程序名含 NUL")
        })?;
        let cargs: Vec<CString> = args
            .iter()
            .map(|arg| CString::new(arg.as_str()).unwrap_or_default())
            .collect();
        // 环境变量在 fork 之前准备好，避免子进程里再做内存分配
        let term = CString::new("TERM").unwrap();
        let term_value = CString::new("xterm-256color").unwrap();
        let colorterm = CString::new("COLORTERM").unwrap();
        let colorterm_value = CString::new("truecolor").unwrap();
        let program_key = CString::new("TERM_PROGRAM").unwrap();
        let program_value = CString::new("yl-term").unwrap();

        let mut argv: Vec<*const libc::c_char> =
            Vec::with_capacity(cargs.len() + 2);
        argv.push(cprogram.as_ptr());
        for arg in &cargs {
            argv.push(arg.as_ptr());
        }
        argv.push(std::ptr::null());

        let winsize = libc::winsize {
            ws_row: rows.max(1) as u16,
            ws_col: cols.max(1) as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut master: libc::c_int = 0;
        let mut slave: libc::c_int = 0;

        let ok = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                &winsize,
            )
        };
        if ok != 0 {
            return Err(io::Error::last_os_error());
        }

        let pid = unsafe { libc::fork() };
        if pid < 0 {
            let error = io::Error::last_os_error();
            unsafe {
                libc::close(master);
                libc::close(slave);
            }
            return Err(error);
        }
        if pid == 0 {
            // 子进程：只做「成为终端会话首领 + 换掉自己」这两件事
            unsafe {
                libc::close(master);
                libc::setsid();
                libc::ioctl(slave, libc::TIOCSCTTY as _, 0);
                libc::dup2(slave, 0);
                libc::dup2(slave, 1);
                libc::dup2(slave, 2);
                if slave > 2 {
                    libc::close(slave);
                }
                libc::setenv(term.as_ptr(), term_value.as_ptr(), 1);
                libc::setenv(colorterm.as_ptr(), colorterm_value.as_ptr(), 1);
                libc::setenv(program_key.as_ptr(), program_value.as_ptr(), 1);
                libc::execvp(cprogram.as_ptr(), argv.as_ptr());
                libc::_exit(127);
            }
        }

        unsafe {
            libc::close(slave);
        }
        set_nonblocking(master)?;
        Ok(Self {
            master,
            pid,
            pending: Vec::new(),
        })
    }

    pub fn master(&self) -> RawFd {
        self.master
    }

    pub fn pid(&self) -> libc::pid_t {
        self.pid
    }

    /// 写入字节；缓冲满时剩下的部分留到下一轮。
    pub fn write(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        self.flush();
    }

    /// 尽量把待写队列吐出去。
    pub fn flush(&mut self) {
        while !self.pending.is_empty() {
            let written = unsafe {
                libc::write(
                    self.master,
                    self.pending.as_ptr() as *const libc::c_void,
                    self.pending.len(),
                )
            };
            if written > 0 {
                self.pending.drain(..written as usize);
                continue;
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => break,
                _ => {
                    self.pending.clear();
                    break;
                }
            }
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// 通知子进程终端尺寸变了。
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let winsize = libc::winsize {
            ws_row: rows.max(1) as u16,
            ws_col: cols.max(1) as u16,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        unsafe {
            libc::ioctl(self.master, libc::TIOCSWINSZ as _, &winsize);
        }
    }

    /// 子进程是否已退出；退出时返回退出码。
    pub fn try_exit(&mut self) -> Option<i32> {
        let mut status: libc::c_int = 0;
        let result =
            unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
        if result <= 0 {
            return None;
        }
        if libc::WIFEXITED(status) {
            Some(libc::WEXITSTATUS(status))
        } else if libc::WIFSIGNALED(status) {
            Some(128 + libc::WTERMSIG(status))
        } else {
            Some(0)
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            let mut status: libc::c_int = 0;
            // 已经被 `try_exit` 回收过就别再发信号：pid 可能已经复用给别的进程。
            if libc::waitpid(self.pid, &mut status, libc::WNOHANG) != 0 {
                libc::close(self.master);
                return;
            }
            // 子进程是 `setsid` 出来的会话首领，进程组号等于 pid，所以按组发
            // 信号能连带它派生的 `vim`、`htop` 一起收走。
            libc::kill(-self.pid, libc::SIGHUP);
            // 被作业控制停住的进程收不到挂断信号，`SIGCONT` 先把它叫醒。
            libc::kill(-self.pid, libc::SIGCONT);
            // 交互式 shell 有可能忽略挂断信号，因此只等 150ms：超时就强杀。
            // 关窗格的路径在主线程上，绝不能在这里无限期阻塞。
            let deadline = Instant::now() + Duration::from_millis(150);
            loop {
                if libc::waitpid(self.pid, &mut status, libc::WNOHANG) != 0 {
                    break;
                }
                if Instant::now() >= deadline {
                    libc::kill(-self.pid, libc::SIGKILL);
                    libc::waitpid(self.pid, &mut status, 0);
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            libc::close(self.master);
        }
    }
}

/// 读端：后台线程把 PTY 输出搬进共享缓冲，并用唤醒管道通知主线程。
pub struct Reader {
    shared: Arc<Mutex<Vec<u8>>>,
    wake_read: RawFd,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Reader {
    pub fn new(master: RawFd) -> io::Result<Self> {
        let mut fds = [0 as libc::c_int; 2];
        let ok = unsafe {
            libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC)
        };
        if ok != 0 {
            return Err(io::Error::last_os_error());
        }
        let (wake_read, wake_write) = (fds[0], fds[1]);
        let shared = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread_shared = Arc::clone(&shared);
        let thread_stop = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name(String::from("yl-term-pty"))
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    if thread_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let mut pfd = libc::pollfd {
                        fd: master,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let ready = unsafe { libc::poll(&mut pfd, 1, 200) };
                    if ready <= 0 {
                        continue;
                    }
                    let read = unsafe {
                        libc::read(
                            master,
                            buf.as_mut_ptr() as *mut libc::c_void,
                            buf.len(),
                        )
                    };
                    if read > 0 {
                        if let Ok(mut queue) = thread_shared.lock() {
                            queue.extend_from_slice(&buf[..read as usize]);
                        }
                        unsafe {
                            libc::write(
                                wake_write,
                                b"x".as_ptr() as *const libc::c_void,
                                1,
                            );
                        }
                    } else if read == 0 {
                        break;
                    } else {
                        let error = io::Error::last_os_error();
                        if error.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                }
                unsafe {
                    libc::close(wake_write);
                }
            })
            .map_err(|error| io::Error::other(error.to_string()))?;

        Ok(Self {
            shared,
            wake_read,
            stop,
            handle: Some(handle),
        })
    }

    /// 主循环该监听的那个 fd。
    pub fn wake_fd(&self) -> RawFd {
        self.wake_read
    }

    /// 排空唤醒管道并取走全部待处理输出。
    pub fn take(&mut self) -> Vec<u8> {
        let mut buf = [0u8; 64];
        loop {
            let read = unsafe {
                libc::read(
                    self.wake_read,
                    buf.as_mut_ptr() as *mut libc::c_void,
                    buf.len(),
                )
            };
            if read <= 0 {
                break;
            }
        }
        let mut queue = match self.shared.lock() {
            Ok(queue) => queue,
            Err(poisoned) => poisoned.into_inner(),
        };
        std::mem::take(&mut *queue)
    }

    /// 停止线程并回收。
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        unsafe {
            libc::close(self.wake_read);
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let ok =
        unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if ok < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// 同时等多个 fd（Wayland 连接、PTY 唤醒、IPC 唤醒），任一可读即返回。
///
/// 三者合并进同一次 `poll`，所以静止时进程只挂在一个阻塞点上，
/// 任意一路有事件都能立刻醒来，不需要固定频率轮询。
pub fn poll_many(fds: &[RawFd], timeout_ms: i32) -> bool {
    let mut pfds: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let ready = unsafe {
        libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms)
    };
    ready > 0
}

/// 从环境变量取用户 shell，找不到时回退到 `/bin/sh`。
pub fn default_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| String::from("/bin/sh"))
}
