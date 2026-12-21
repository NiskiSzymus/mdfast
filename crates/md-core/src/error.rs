use std::fmt;
use std::io;

use crate::encoding::TextEncoding;

/// Errors returned by headless document operations.
#[derive(Debug)]
pub enum CoreError {
    ExternalChange,
    UnsavedChanges,
    Io(io::Error),
    InvalidUtf8(std::str::Utf8Error),
    EncodingUnmappable {
        encoding: TextEncoding,
    },
    InvalidRange {
        start: usize,
        end: usize,
        len: usize,
    },
    InvalidCharBoundary {
        offset: usize,
    },
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExternalChange => write!(f, "File changed on disk. Reload or save a copy."),
            Self::UnsavedChanges => write!(f, "Save or discard changes before reloading"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidUtf8(err) => write!(f, "Invalid UTF-8 sequence: {err}"),
            Self::EncodingUnmappable { encoding } => {
                write!(
                    f,
                    "Document contains characters that cannot be encoded as {}",
                    encoding.label()
                )
            }
            Self::InvalidRange { start, end, len } => {
                write!(
                    f,
                    "Byte range {start}..{end} out of bounds for length {len}"
                )
            }
            Self::InvalidCharBoundary { offset } => {
                write!(f, "Byte offset {offset} is not on a UTF-8 char boundary")
            }
        }
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::InvalidUtf8(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for CoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<std::str::Utf8Error> for CoreError {
    fn from(value: std::str::Utf8Error) -> Self {
        Self::InvalidUtf8(value)
    }
}
