use std::borrow::Cow;

use encoding_rs::{ISO_8859_2, WINDOWS_1250};

use crate::error::CoreError;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const DETECT_SAMPLE_BYTES: usize = 64 * 1024;

/// Line-ending convention locked per document at load time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    #[inline]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    #[inline]
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
        }
    }

    pub fn os_default() -> Self {
        if cfg!(windows) {
            Self::CrLf
        } else {
            Self::Lf
        }
    }

    /// Detects the dominant line ending by sampling the leading 64 KiB.
    pub fn detect(text: &str) -> Self {
        let end = text.len().min(DETECT_SAMPLE_BYTES);
        let sample = &text.as_bytes()[..end];

        let mut crlf = 0usize;
        let mut lf = 0usize;
        let mut i = 0;
        while i < sample.len() {
            if sample[i] == b'\r' && i + 1 < sample.len() && sample[i + 1] == b'\n' {
                crlf += 1;
                i += 2;
            } else if sample[i] == b'\n' {
                lf += 1;
                i += 1;
            } else {
                i += 1;
            }
        }

        if crlf > 0 && crlf >= lf {
            Self::CrLf
        } else {
            Self::Lf
        }
    }
}

/// Supported text encodings for loading and saving without silent loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    Utf8,
    Windows1250,
    Iso88592,
}

impl TextEncoding {
    #[inline]
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Windows1250 => "Windows-1250",
            Self::Iso88592 => "ISO-8859-2",
        }
    }
}

/// Result of decoding raw file bytes into UTF-8 plus preserved metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: TextEncoding,
    pub has_bom: bool,
    pub line_ending: LineEnding,
}

/// Decodes raw bytes, preserving UTF-8 BOM and auto-detecting Windows-1250 / ISO-8859-2.
pub fn decode_auto(bytes: &[u8]) -> DecodedText {
    if let Some(rest) = bytes.strip_prefix(UTF8_BOM)
        && let Ok(text) = std::str::from_utf8(rest)
    {
        return DecodedText {
            line_ending: LineEnding::detect(text),
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
            has_bom: true,
        };
    }

    if let Ok(text) = std::str::from_utf8(bytes) {
        return DecodedText {
            line_ending: LineEnding::detect(text),
            text: text.to_owned(),
            encoding: TextEncoding::Utf8,
            has_bom: false,
        };
    }

    let guessed = guess_legacy_encoding(bytes);
    decode_with(bytes, guessed).unwrap_or_else(|_| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        DecodedText {
            line_ending: LineEnding::detect(&text),
            text,
            encoding: TextEncoding::Utf8,
            has_bom: false,
        }
    })
}

/// Decodes raw bytes using an explicitly requested encoding ("Open with Encoding").
pub fn decode_with(bytes: &[u8], encoding: TextEncoding) -> Result<DecodedText, CoreError> {
    match encoding {
        TextEncoding::Utf8 => {
            let (body, has_bom) = match bytes.strip_prefix(UTF8_BOM) {
                Some(rest) => (rest, true),
                None => (bytes, false),
            };
            let text = std::str::from_utf8(body)?.to_owned();
            Ok(DecodedText {
                line_ending: LineEnding::detect(&text),
                text,
                encoding,
                has_bom,
            })
        }
        TextEncoding::Windows1250 => {
            let (decoded, _, _) = WINDOWS_1250.decode(bytes);
            let text = decoded.into_owned();
            Ok(DecodedText {
                line_ending: LineEnding::detect(&text),
                text,
                encoding,
                has_bom: false,
            })
        }
        TextEncoding::Iso88592 => {
            let (decoded, _, _) = ISO_8859_2.decode(bytes);
            let text = decoded.into_owned();
            Ok(DecodedText {
                line_ending: LineEnding::detect(&text),
                text,
                encoding,
                has_bom: false,
            })
        }
    }
}

/// Encodes UTF-8 text back into the locked encoding and optional UTF-8 BOM.
/// Fails rather than substituting unmappable characters silently.
pub fn encode_with(text: &str, encoding: TextEncoding, has_bom: bool) -> Result<Vec<u8>, CoreError> {
    match encoding {
        TextEncoding::Utf8 => {
            let mut out = Vec::with_capacity(text.len() + if has_bom { UTF8_BOM.len() } else { 0 });
            if has_bom {
                out.extend_from_slice(UTF8_BOM);
            }
            out.extend_from_slice(text.as_bytes());
            Ok(out)
        }
        TextEncoding::Windows1250 => {
            let (encoded, _, had_errors) = WINDOWS_1250.encode(text);
            if had_errors {
                return Err(CoreError::EncodingUnmappable { encoding });
            }
            Ok(encoded.into_owned())
        }
        TextEncoding::Iso88592 => {
            let (encoded, _, had_errors) = ISO_8859_2.encode(text);
            if had_errors {
                return Err(CoreError::EncodingUnmappable { encoding });
            }
            Ok(encoded.into_owned())
        }
    }
}

/// Normalizes incoming line breaks in inserted text (e.g. clipboard paste) to `target`.
pub fn normalize_line_endings(input: &str, target: LineEnding) -> Cow<'_, str> {
    let has_crlf = input.contains("\r\n");
    let has_bare_lf = input
        .as_bytes()
        .windows(2)
        .any(|w| w[0] != b'\r' && w[1] == b'\n')
        || input.starts_with('\n');

    match target {
        LineEnding::Lf if !has_crlf => Cow::Borrowed(input),
        LineEnding::CrLf if !has_bare_lf => Cow::Borrowed(input),
        LineEnding::Lf => Cow::Owned(input.replace("\r\n", "\n")),
        LineEnding::CrLf => {
            let mut out = String::with_capacity(input.len() + 16);
            let bytes = input.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                    out.push_str("\r\n");
                    i += 2;
                } else if bytes[i] == b'\n' {
                    out.push_str("\r\n");
                    i += 1;
                } else {
                    let ch = input[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
            Cow::Owned(out)
        }
    }
}

/// Distinguishes Windows-1250 from ISO-8859-2 on non-UTF-8 Central European files.
/// Bytes `0x80..=0x9F` are printable in Windows-1250 (e.g. `ś`, `ź`, `Ś`, `Ź`, smart quotes),
/// whereas ISO-8859-2 reserves that range as C1 control codes.
fn guess_legacy_encoding(bytes: &[u8]) -> TextEncoding {
    let sample = &bytes[..bytes.len().min(DETECT_SAMPLE_BYTES)];
    let has_cp1250_range = sample.iter().any(|&b| (0x80..=0x9F).contains(&b));
    if has_cp1250_range {
        TextEncoding::Windows1250
    } else {
        let has_latin2_polish = sample
            .iter()
            .any(|&b| matches!(b, 0xA1 | 0xA6 | 0xAC | 0xB1 | 0xB6 | 0xBC));
        if has_latin2_polish {
            TextEncoding::Iso88592
        } else {
            TextEncoding::Windows1250
        }
    }
}
