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
    quit_drained: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn start(name: &str, repaint: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, requests) = mpsc::sync_channel(16);
        let stop = Arc::new(AtomicBool::new(false));
        let quit_drained = Arc::new(AtomicBool::new(false));
        let drained = quit_drained.clone();
        let pipe = Pipe::new(name)?;
        let stopped = stop.clone();
        let thread = thread::Builder::new()
            .name("ui-probe-pipe".into())
            .spawn(move || {
                pipe.serve(sender, stopped, drained, repaint);
            })?;
        Ok(Self {
            requests,
            stop,
            quit_drained,
            thread: Some(thread),
        })
    }

    pub fn quit_reply_drained(&self) -> bool {
        self.quit_drained.load(Ordering::Acquire)
    }

    pub fn try_recv(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // Cancel a pending quit flush if the window closes independently.
            // Repeating closes the small race before the worker enters the I/O call.
            while !thread.is_finished() {
                unsafe {
                    windows_sys::Win32::System::IO::CancelSynchronousIo(thread.as_raw_handle())
                };
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = thread.join();
        }
    }
}

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    },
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

    fn serve(
        self,
        sender: mpsc::SyncSender<Request>,
        stop: Arc<AtomicBool>,
        quit_drained: Arc<AtomicBool>,
        repaint: impl Fn(),
    ) {
        let handle = self.0.as_raw_handle();
        while !stop.load(Ordering::Acquire) {
            // SAFETY: this thread exclusively owns a nonblocking pipe handle.
            let listening = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0;
            let status = if listening {
                ERROR_PIPE_LISTENING
            } else {
                io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or_default() as u32
            };
            match status {
                ERROR_PIPE_CONNECTED => {}
                ERROR_NO_DATA => {
                    // A peer can close between two accepts; reset the instance.
                    unsafe { DisconnectNamedPipe(handle) };
                    continue;
                }
                ERROR_PIPE_LISTENING => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                _ => return,
            }
            let mut input = Vec::new();
            while !stop.load(Ordering::Acquire) {
                if let Some(end) = input.iter().position(|byte| *byte == b'\n') {
                    let line: Vec<_> = input.drain(..=end).collect();
                    let mut quit_requested = false;
                    let reply = match std::str::from_utf8(&line) {
                        Ok(line) => {
                            let (reply, response) = mpsc::sync_channel(1);
                            let command = crate::parse(line);
                            quit_requested = matches!(command, Ok(Command::Quit));
                            if sender.try_send(Request { command, reply }).is_err() {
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
                    if quit_requested {
                        // This worker may wait for the client; the UI only polls the
                        // completion flag and Drop can cancel the synchronous flush.
                        if !stop.load(Ordering::Acquire) {
                            unsafe { FlushFileBuffers(handle) };
                        }
                        quit_drained.store(true, Ordering::Release);
                        repaint();
                        return;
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
    fn shutdown_cancels_a_quit_flush_when_the_client_never_reads() {
        let name = format!("{NAME}-unread-quit-{}", std::process::id());
        let server = Server::start(&name, || {}).unwrap();
        let mut client = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
            .unwrap();
        client.write_all(b"quit\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let request = loop {
            if let Some(request) = server.try_recv() {
                break request;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        request.reply.send("{\"ok\":true}".into()).unwrap();
        thread::sleep(Duration::from_millis(30));
        assert!(!server.quit_reply_drained());
        let started = Instant::now();
        drop(server);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_client_that_disconnects_before_accept_does_not_poison_the_endpoint() {
        let name = format!("{NAME}-early-close-{}", std::process::id());
        // Hold the server before its first accept to force ERROR_NO_DATA reliably.
        let pipe = Pipe::new(&name).unwrap();
        let first = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name)
            .unwrap();
        drop(first);
        let (sender, requests) = mpsc::sync_channel(16);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            pipe.serve(sender, stopped, Arc::new(AtomicBool::new(false)), || {})
        });
        let server = Server {
            requests,
            stop,
            quit_drained: Arc::new(AtomicBool::new(false)),
            thread: Some(thread),
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut client = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&name)
            {
                Ok(client) => break client,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
                Err(error) => panic!("endpoint did not recover: {error}"),
            }
        };
        client.write_all(b"state viewer\n").unwrap();
        let request = loop {
            if let Some(request) = server.try_recv() {
                break request;
            }
            assert!(
                Instant::now() < deadline,
                "reconnected request was not accepted"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(request.command, Ok(Command::State("viewer".into())));
    }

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
