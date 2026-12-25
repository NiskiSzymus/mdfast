//! A separate request/reply lane. File opens keep their original wire format and ACK.
use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::SyncSender;

pub(super) const TAG: [u8; 4] = *b"MDB1";
const LIMIT: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

pub struct BridgeRequest {
    pub payload: String,
    pub reply: mpsc::Sender<String>,
}

fn read_message(input: &mut impl Read) -> io::Result<String> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

// Windows named pipes have no receive timeout in interprocess.
struct TimedReader<'a>(&'a mut Stream, Instant);
impl Read for TimedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= self.1 {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                result => return result,
            }
        }
    }
}

fn receive(stream: &mut Stream) -> io::Result<String> {
    stream.set_nonblocking(true)?;
    let result = read_message(&mut TimedReader(stream, Instant::now() + TIMEOUT));
    stream.set_nonblocking(false)?;
    result
}

fn write_message(out: &mut impl Write, body: &str) -> io::Result<()> {
    if body.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    out.write_all(&(body.len() as u32).to_le_bytes())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

/// None means no listener. Never retry a request once sent.
pub fn bridge_call(endpoint: &str, body: &str) -> io::Result<Option<String>> {
    let name = endpoint.to_ns_name::<GenericNamespaced>()?;
    let Ok(mut stream) = Stream::connect(name) else {
        return Ok(None);
    };
    stream.write_all(&TAG)?;
    write_message(&mut stream, body)?;
    // The server bounds the UI wait. Keep client reads blocking on Windows,
    // where changing the client handle mode can fail with ERROR_PIPE_BUSY.
    read_message(&mut stream).map(Some)
}

pub(super) fn serve(
    mut stream: Stream,
    tx: &SyncSender<BridgeRequest>,
    workers: &Arc<AtomicUsize>,
) {
    if workers.fetch_add(1, Ordering::Relaxed) >= 8 {
        workers.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let count = Arc::clone(workers);
    let tx = tx.clone();
    if thread::Builder::new()
        .name("mdfast-bridge".into())
        .spawn(move || {
            let mut handle = || -> io::Result<()> {
                let payload = receive(&mut stream)?;
                let (reply, rx) = mpsc::channel();
                tx.try_send(BridgeRequest { payload, reply })
                    .map_err(|_| io::ErrorKind::WouldBlock)?;
                let result = rx
                    .recv_timeout(TIMEOUT)
                    .map_err(|_| io::ErrorKind::TimedOut)?;
                write_message(&mut stream, &result)
            };
            let _ = handle();
            count.fetch_sub(1, Ordering::Relaxed);
        })
        .is_err()
    {
        workers.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_bridge_does_not_block_normal_file_ipc() {
        let endpoint = format!("mdfast-reply-{}.sock", std::process::id());
        let server = IpcServer::bind(endpoint.clone()).unwrap();
        let address = endpoint.clone();
        let client = thread::spawn(move || bridge_call(&address, "żółć"));
        let request = server
            .bridge_receiver()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        assert_eq!(request.payload, "żółć");
        assert!(matches!(
            try_forward(&endpoint, &[]),
            ForwardResult::Forwarded
        ));
        let body = "x".repeat(256 * 1024);
        request.reply.send(body.clone()).unwrap();
        assert_eq!(client.join().unwrap().unwrap(), Some(body));
    }

    #[test]
    fn reject_invalid_frames() {
        assert!(read_message(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read_message(&mut &[1, 0, 0, 0, 255][..]).is_err());
    }
}
