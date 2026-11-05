//! Bounded, local named-pipe transport. No I/O runs on the UI thread.

use crate::{Command, ParseError};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

pub const NAME: &str = r"\\.\pipe\gloamere-ui-probe";
const MAX_LINE: usize = 16 * 1024;

pub struct Request {
    pub command: Result<Command, ParseError>,
    pub reply: mpsc::SyncSender<String>,
}

pub struct Server {
    requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(name: &str, repaint: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, requests) = mpsc::sync_channel(16);
        let stop = Arc::new(AtomicBool::new(false));
        let pipe = Pipe::new(name)?;
        let stopped = stop.clone();
        let thread = thread::Builder::new()
            .name("ui-probe-pipe".into())
            .spawn(move || {
                pipe.serve(sender, stopped, repaint);
            })?;
        Ok(Self {
            requests,
            stop,
            thread: Some(thread),
        })
    }

    pub fn try_recv(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile},
    System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_NOWAIT,
        PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe,
    },
};

struct Pipe(OwnedHandle);
impl Pipe {
    fn new(name: &str) -> io::Result<Self> {
        let name: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the UTF-16 name is terminated, and the returned handle is owned.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                65536,
                65536,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    fn serve(self, sender: mpsc::SyncSender<Request>, stop: Arc<AtomicBool>, repaint: impl Fn()) {
        let handle = self.0.as_raw_handle();
        while !stop.load(Ordering::Acquire) {
            // SAFETY: this thread exclusively owns a nonblocking pipe handle.
            let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0
                || io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32);
            if !connected {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            let mut input = Vec::new();
            while !stop.load(Ordering::Acquire) {
                if let Some(end) = input.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<_> = input.drain(..=end).collect();
                    let reply = match std::str::from_utf8(&line) {
                        Ok(line) => {
                            let (reply, response) = mpsc::sync_channel(1);
                            if sender
                                .try_send(Request {
                                    command: crate::parse(line),
                                    reply,
                                })
                                .is_err()
                            {
                                break;
                            }
                            repaint();
                            let deadline = Instant::now() + Duration::from_secs(5);
                            loop {
                                if stop.load(Ordering::Acquire) {
                                    return;
                                }
                                match response.recv_timeout(Duration::from_millis(10)) {
                                    Ok(reply) => break reply,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                                        break "{\"error\":\"界面请求已取消\"}".into();
                                    }
                                    Err(_) if Instant::now() >= deadline => {
                                        break "{\"error\":\"界面请求超时\"}".into();
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                        Err(_) => "{\"error\":\"命令必须是 UTF-8\"}".into(),
                    };
                    let reply = if reply.len() > 65535 {
                        "{\"error\":\"响应过大\"}".to_owned()
                    } else {
                        reply
                    } + "\n";
                    let mut written = 0;
                    // SAFETY: reply bytes remain valid for this nonblocking write.
                    if unsafe {
                        WriteFile(
                            handle,
                            reply.as_ptr(),
                            reply.len() as u32,
                            &mut written,
                            std::ptr::null_mut(),
                        )
                    } == 0
                        || written as usize != reply.len()
                    {
                        break;
                    }
                    continue;
                }
                let mut available = 0;
                // SAFETY: PeekNamedPipe does not consume data and cannot block here.
                if unsafe {
                    PeekNamedPipe(
                        handle,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut available,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    break;
                }
                if available == 0 {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                let mut buffer = [0u8; 1024];
                let mut read = 0;
                // SAFETY: buffer is writable and its exact capacity is supplied.
                if unsafe {
                    ReadFile(
                        handle,
                        buffer.as_mut_ptr(),
                        available.min(buffer.len() as u32),
                        &mut read,
                        std::ptr::null_mut(),
                    )
                } == 0
                {
                    break;
                }
                input.extend_from_slice(&buffer[..read as usize]);
                if input.len() > MAX_LINE {
                    break;
                }
            }
            // SAFETY: disconnect only this server's current client.
            unsafe { DisconnectNamedPipe(handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::time::{Duration, Instant};

    #[test]
    fn real_pipe_parses_lines_reconnects_and_stops_with_an_idle_client() {
        let name = format!("{NAME}-test-{}", std::process::id());
        let server = Server::start(&name, || {}).expect("start named pipe");
        for _ in 0..2 {
            let mut client = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
                .unwrap();
            client.write_all(b"state viewer\r\n").unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let request = loop {
                if let Some(request) = server.try_recv() {
                    break request;
                }
                assert!(Instant::now() < deadline, "pipe request did not arrive");
                thread::sleep(Duration::from_millis(5));
            };
            assert_eq!(request.command, Ok(Command::State("viewer".into())));
            request.reply.send("{\"ok\":true}".into()).unwrap();
            let mut line = String::new();
            BufReader::new(client).read_line(&mut line).unwrap();
            assert_eq!(line, "{\"ok\":true}\n");
            thread::sleep(Duration::from_millis(30));
        }
        let _idle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
            .unwrap();
        let started = Instant::now();
        drop(server);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
