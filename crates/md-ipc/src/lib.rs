use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, Stream, ToNsName,
    traits::{ListenerExt as _, Stream as _},
};

const ACK: &[u8; 2] = b"OK";
mod bridge;
pub use bridge::{BridgeRequest, bridge_call};
const MAX_MESSAGE_PATHS: u32 = 1_024;
const MAX_PATH_BYTES: u32 = 64 * 1024;

/// Default single-instance endpoint name derived from the current OS user.
pub fn default_endpoint_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_owned());
    let sanitized: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("mdfast-{sanitized}.sock")
}

/// Message delivered to the primary running instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcRequest {
    Focus,
    OpenFiles(Vec<PathBuf>),
}

/// Outcome when a secondary launch attempts to forward CLI arguments to a primary instance.
#[derive(Debug)]
pub enum ForwardResult {
    /// A primary instance accepted the request; this process can exit immediately.
    Forwarded,
    /// No primary instance is listening on the endpoint.
    NoPrimary,
}

/// Attempts to forward requested file paths to an already-running primary instance.
///
/// This runs before window/GPU initialization so warm tab opens stay under 10 ms.
pub fn try_forward(endpoint: &str, paths: &[PathBuf]) -> ForwardResult {
    let Ok(name) = endpoint.to_ns_name::<GenericNamespaced>() else {
        return ForwardResult::NoPrimary;
    };
    let Ok(mut stream) = Stream::connect(name) else {
        return ForwardResult::NoPrimary;
    };

    if write_request(&mut stream, paths).is_err() {
        return ForwardResult::NoPrimary;
    }

    let mut ack = [0u8; 2];
    if stream.read_exact(&mut ack).is_ok() && &ack == ACK {
        ForwardResult::Forwarded
    } else {
        ForwardResult::NoPrimary
    }
}

/// Background single-instance IPC server receiving requests over OS named pipes / Unix sockets.
pub struct IpcServer {
    endpoint: String,
    rx: Receiver<IpcRequest>,
    bridge: Receiver<BridgeRequest>,
    stopping: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl IpcServer {
    /// Binds `endpoint` and spawns a lightweight listener thread.
    pub fn bind(endpoint: impl Into<String>) -> io::Result<Self> {
        let endpoint = endpoint.into();
        let name = endpoint.as_str().to_ns_name::<GenericNamespaced>()?;
        let listener = ListenerOptions::new().name(name).create_sync()?;

        let (tx, rx) = mpsc::channel();
        let (bridge_tx, bridge) = mpsc::sync_channel(8);
        let workers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stopping);
        let handle = thread::Builder::new()
            .name("mdfast-ipc".to_owned())
            .spawn(move || {
                let mut incoming = listener.incoming();
                while !stop_flag.load(Ordering::Acquire) {
                    let Some(conn) = incoming.next() else {
                        break;
                    };
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = conn else {
                        continue;
                    };
                    let mut tag = [0; 4];
                    if stream.read_exact(&mut tag).is_err() {
                        continue;
                    }
                    if tag == bridge::TAG {
                        bridge::serve(stream, &bridge_tx, &workers);
                        continue;
                    }
                    match read_request(&mut stream, u32::from_le_bytes(tag)) {
                        Ok(req) => {
                            let _ = stream.write_all(ACK);
                            let _ = stream.flush();
                            if tx.send(req).is_err() {
                                break;
                            }
                        }
                        Err(_) => {
                            // Ignore malformed or shutdown probe connections.
                        }
                    }
                }
            })?;

        Ok(Self {
            endpoint,
            rx,
            bridge,
            stopping,
            handle: Some(handle),
        })
    }

    /// Returns the endpoint identifier this server is bound to.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns a reference to the channel receiving forwarded requests.
    pub fn receiver(&self) -> &Receiver<IpcRequest> {
        &self.rx
    }

    pub fn bridge_receiver(&self) -> &Receiver<BridgeRequest> {
        &self.bridge
    }

    /// Shuts down the background listener thread cleanly.
    pub fn shutdown(mut self) {
        self.stop_thread();
    }

    fn stop_thread(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.stopping.store(true, Ordering::Release);
            // Keep the wake-up connection alive until the listener thread exits.
            // On Windows named pipes, dropping a client before `ConnectNamedPipe`
            // runs causes `interprocess` to observe `ERROR_NO_DATA`, disconnect, and
            // continue blocking forever.
            let mut wake: Option<Stream> = None;
            let deadline = Instant::now() + Duration::from_secs(2);
            while !handle.is_finished() && Instant::now() < deadline {
                if wake.is_none()
                    && let Ok(name) = self.endpoint.as_str().to_ns_name::<GenericNamespaced>()
                    && let Ok(mut stream) = Stream::connect(name)
                {
                    // Invalid count sentinel (> MAX_MESSAGE_PATHS) ensures even a
                    // racing `read_request` returns immediately instead of blocking.
                    let _ = stream.write_all(&u32::MAX.to_le_bytes());
                    let _ = stream.flush();
                    wake = Some(stream);
                }
                if !handle.is_finished() {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            drop(wake);
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.stop_thread();
    }
}

fn write_request(writer: &mut impl Write, paths: &[PathBuf]) -> io::Result<()> {
    let count = u32::try_from(paths.len())
        .unwrap_or(MAX_MESSAGE_PATHS)
        .min(MAX_MESSAGE_PATHS);
    writer.write_all(&count.to_le_bytes())?;
    for path in paths.iter().take(count as usize) {
        let absolute = std::path::absolute(path)?;
        let raw = absolute.to_string_lossy();
        let bytes = raw.as_bytes();
        let len = u32::try_from(bytes.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "IPC path exceeds u32 length")
        })?;
        writer.write_all(&len.to_le_bytes())?;
        writer.write_all(bytes)?;
    }
    writer.flush()
}

fn read_request(reader: &mut impl Read, count: u32) -> io::Result<IpcRequest> {
    if count > MAX_MESSAGE_PATHS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC request exceeds maximum path count",
        ));
    }

    if count == 0 {
        return Ok(IpcRequest::Focus);
    }

    let mut paths = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let mut len_buf = [0u8; 4];
        reader.read_exact(&mut len_buf)?;
        let len = u32::from_le_bytes(len_buf);
        if len > MAX_PATH_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "IPC path exceeds maximum allowed length",
            ));
        }
        let mut buf = vec![0u8; len as usize];
        reader.read_exact(&mut buf)?;
        let s = String::from_utf8(buf).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "IPC path is not valid UTF-8")
        })?;
        paths.push(PathBuf::from(s));
    }

    Ok(IpcRequest::OpenFiles(paths))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn unique_endpoint() -> String {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("mdfast-test-{}-{seq}.sock", std::process::id())
    }

    #[test]
    fn forward_focus_and_files_roundtrip() {
        let endpoint = unique_endpoint();
        let server = IpcServer::bind(&endpoint).expect("bind IPC server");

        let files = vec![
            std::env::current_dir().unwrap().join("first.md"),
            std::env::current_dir().unwrap().join("zażółć.md"),
        ];
        assert!(matches!(
            try_forward(&endpoint, &files),
            ForwardResult::Forwarded
        ));
        assert!(matches!(
            try_forward(&endpoint, &[]),
            ForwardResult::Forwarded
        ));

        let first = server
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("receive open request");
        assert_eq!(first, IpcRequest::OpenFiles(files));

        let second = server
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .expect("receive focus request");
        assert_eq!(second, IpcRequest::Focus);

        server.shutdown();
    }

    #[test]
    fn relative_file_is_resolved_in_sending_process() {
        const KEY: &str = "MDFAST_TEST_FORWARD_ENDPOINT";
        if let Ok(endpoint) = std::env::var(KEY) {
            assert!(matches!(
                try_forward(&endpoint, &["notes.md".into()]),
                ForwardResult::Forwarded
            ));
            return;
        }
        let endpoint = unique_endpoint();
        let server = IpcServer::bind(&endpoint).unwrap();
        let dir = std::env::temp_dir();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(&dir)
            .env(KEY, endpoint)
            .args([
                "--exact",
                "tests::relative_file_is_resolved_in_sending_process",
            ])
            .output()
            .unwrap();
        assert!(result.status.success());
        let request = server
            .receiver()
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        let IpcRequest::OpenFiles(paths) = request else {
            panic!("expected a file open request");
        };
        assert_eq!(paths.len(), 1);
        let path = &paths[0];
        assert!(path.is_absolute());
        assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("notes.md")));
        // macOS may resolve /var to /private/var in the child process.
        assert_eq!(
            std::fs::canonicalize(path.parent().unwrap()).unwrap(),
            std::fs::canonicalize(dir).unwrap()
        );
    }

    #[test]
    fn forward_without_server_returns_no_primary() {
        let endpoint = unique_endpoint();
        assert!(matches!(
            try_forward(&endpoint, &[PathBuf::from("a.md")]),
            ForwardResult::NoPrimary
        ));
    }

    #[test]
    fn shutdown_does_not_deadlock_after_immediate_request() {
        for _ in 0..50 {
            let endpoint = unique_endpoint();
            let server = IpcServer::bind(&endpoint).expect("bind IPC server");
            assert!(matches!(
                try_forward(&endpoint, &[]),
                ForwardResult::Forwarded
            ));
            let req = server
                .receiver()
                .recv_timeout(Duration::from_secs(2))
                .expect("receive focus request");
            assert_eq!(req, IpcRequest::Focus);
            server.shutdown();
        }
    }
}
