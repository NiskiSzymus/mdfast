//! Private, versioned protocol between the editor and its optional companion.
//! Only Call may originate from a local socket. All UI actions use private pipes.
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

pub const MAX_DOCUMENT: usize = 1024 * 1024;
pub const HOST_ARG: &str = "--host-v1";
pub const MAX_LINE: u64 = 32 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    Call(String),
    Closed(String),
    Changed(String),
    Action {
        id: String,
        action: String,
        text: String,
        selection: (usize, usize),
        comment: String,
    },
    Workspace,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Effect {
    Open {
        id: String,
        path: Option<PathBuf>,
        title: String,
        content: String,
    },
    Focus(String),
    Detach(String),
    Replace {
        id: String,
        expected: String,
        content: String,
    },
    Preview {
        title: String,
        content: String,
    },
    Copy(String),
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Panel {
    pub id: String,
    pub heading: String,
    pub lines: Vec<String>,
    pub buttons: Vec<(String, String)>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub refresh_only: bool,
    pub result: Option<String>,
    pub effect: Option<Effect>,
    pub panel: Option<Panel>,
    pub message: Option<String>,
}

pub fn send(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

pub fn line(reader: &mut impl BufRead, limit: u64) -> io::Result<Option<String>> {
    let mut line = String::new();
    if std::io::Read::take(reader, limit + 1).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if line.len() as u64 > limit || !line.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid or oversized message",
        ));
    }
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    #[test]
    fn frames_require_newline_and_limit() {
        assert!(super::line(&mut &b"123"[..], 4).is_err());
        assert!(super::line(&mut &b"123\n"[..], 3).is_err());
        assert_eq!(
            super::line(&mut &b"123\n"[..], 4).unwrap().unwrap(),
            "123\n"
        );
    }
}
