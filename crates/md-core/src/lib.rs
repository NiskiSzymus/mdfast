pub mod document;
pub mod encoding;
pub mod error;
pub mod history;
pub mod parser;

pub use crop::Rope;
pub use document::{BytePoint, Document, DocumentChange, byte_to_point, write_atomic};
pub use encoding::{DecodedText, LineEnding, TextEncoding, decode_auto, decode_with, encode_with};
pub use error::CoreError;
pub use history::{EditKind, History, Selection, TextEdit, Transaction};
pub use parser::{CodeBlockItem, DocumentFeatures, HeadingItem, InlineTreeSlice, MarkdownEngine};
