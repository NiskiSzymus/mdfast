use std::ops::Range;

/// Semantic token categories for fenced code block highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeTokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Function,
    Operator,
    DiffAdd,
    DiffRemove,
    DiffHeader,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSpan {
    pub range: Range<usize>,
    pub kind: CodeTokenKind,
}

#[derive(Debug, Clone, Copy)]
struct LangSpec {
    keywords: &'static [&'static str],
    line_comment: Option<&'static str>,
    hash_comment: bool,
    dash_comment: bool,
    is_diff: bool,
    is_markup: bool,
    is_rust: bool,
}

const RUST_KW: &[&str] = &[
    "fn", "let", "mut", "const", "static", "pub", "use", "mod", "struct", "enum", "trait", "impl",
    "for", "while", "loop", "if", "else", "match", "return", "break", "continue", "async", "await",
    "move", "ref", "where", "type", "as", "in", "unsafe", "extern", "crate", "super", "self",
    "Self", "true", "false", "dyn", "box",
];
const JS_TS_KW: &[&str] = &[
    "function",
    "const",
    "let",
    "var",
    "return",
    "if",
    "else",
    "for",
    "while",
    "do",
    "switch",
    "case",
    "break",
    "continue",
    "class",
    "extends",
    "implements",
    "interface",
    "type",
    "enum",
    "import",
    "export",
    "from",
    "default",
    "async",
    "await",
    "new",
    "try",
    "catch",
    "finally",
    "throw",
    "typeof",
    "instanceof",
    "in",
    "of",
    "this",
    "super",
    "true",
    "false",
    "null",
    "undefined",
    "void",
    "as",
    "readonly",
    "public",
    "private",
    "protected",
    "static",
];
const PY_KW: &[&str] = &[
    "def", "class", "return", "if", "elif", "else", "for", "while", "break", "continue", "import",
    "from", "as", "pass", "try", "except", "finally", "raise", "with", "yield", "lambda", "and",
    "or", "not", "in", "is", "True", "False", "None", "async", "await", "global", "nonlocal",
    "match", "case", "assert", "del",
];
const C_CPP_KW: &[&str] = &[
    "int",
    "char",
    "float",
    "double",
    "void",
    "long",
    "short",
    "unsigned",
    "signed",
    "const",
    "static",
    "extern",
    "struct",
    "union",
    "enum",
    "typedef",
    "sizeof",
    "if",
    "else",
    "switch",
    "case",
    "default",
    "for",
    "while",
    "do",
    "break",
    "continue",
    "return",
    "goto",
    "class",
    "public",
    "private",
    "protected",
    "virtual",
    "override",
    "template",
    "typename",
    "namespace",
    "using",
    "new",
    "delete",
    "nullptr",
    "true",
    "false",
    "auto",
    "constexpr",
    "noexcept",
    "include",
    "define",
];
const CSHARP_KW: &[&str] = &[
    "using",
    "namespace",
    "class",
    "struct",
    "interface",
    "enum",
    "record",
    "public",
    "private",
    "protected",
    "internal",
    "static",
    "readonly",
    "const",
    "virtual",
    "override",
    "abstract",
    "sealed",
    "async",
    "await",
    "var",
    "void",
    "int",
    "string",
    "bool",
    "double",
    "float",
    "return",
    "if",
    "else",
    "switch",
    "case",
    "for",
    "foreach",
    "in",
    "while",
    "do",
    "break",
    "continue",
    "try",
    "catch",
    "finally",
    "throw",
    "new",
    "this",
    "base",
    "null",
    "true",
    "false",
];
const JAVA_KW: &[&str] = &[
    "package",
    "import",
    "public",
    "private",
    "protected",
    "class",
    "interface",
    "enum",
    "record",
    "extends",
    "implements",
    "static",
    "final",
    "abstract",
    "void",
    "int",
    "long",
    "double",
    "float",
    "boolean",
    "char",
    "byte",
    "short",
    "new",
    "return",
    "if",
    "else",
    "switch",
    "case",
    "for",
    "while",
    "do",
    "break",
    "continue",
    "try",
    "catch",
    "finally",
    "throw",
    "throws",
    "this",
    "super",
    "null",
    "true",
    "false",
    "var",
];
const KOTLIN_KW: &[&str] = &[
    "package",
    "import",
    "fun",
    "val",
    "var",
    "class",
    "object",
    "interface",
    "data",
    "sealed",
    "enum",
    "open",
    "override",
    "private",
    "public",
    "internal",
    "protected",
    "suspend",
    "return",
    "if",
    "else",
    "when",
    "for",
    "while",
    "do",
    "in",
    "is",
    "as",
    "null",
    "true",
    "false",
    "this",
    "super",
    "try",
    "catch",
    "finally",
    "throw",
];
const GO_KW: &[&str] = &[
    "package",
    "import",
    "func",
    "type",
    "struct",
    "interface",
    "map",
    "chan",
    "var",
    "const",
    "return",
    "if",
    "else",
    "for",
    "range",
    "switch",
    "case",
    "default",
    "break",
    "continue",
    "defer",
    "go",
    "select",
    "fallthrough",
    "nil",
    "true",
    "false",
    "make",
    "new",
    "len",
    "cap",
];
const SWIFT_KW: &[&str] = &[
    "import",
    "func",
    "let",
    "var",
    "struct",
    "class",
    "enum",
    "protocol",
    "extension",
    "init",
    "deinit",
    "return",
    "if",
    "else",
    "guard",
    "switch",
    "case",
    "default",
    "for",
    "in",
    "while",
    "repeat",
    "break",
    "continue",
    "async",
    "await",
    "throws",
    "try",
    "catch",
    "nil",
    "true",
    "false",
    "self",
    "Self",
    "public",
    "private",
    "internal",
    "static",
];
const RUBY_KW: &[&str] = &[
    "def",
    "class",
    "module",
    "end",
    "if",
    "elsif",
    "else",
    "unless",
    "case",
    "when",
    "while",
    "until",
    "for",
    "in",
    "do",
    "begin",
    "rescue",
    "ensure",
    "raise",
    "return",
    "yield",
    "break",
    "next",
    "require",
    "include",
    "extend",
    "attr_accessor",
    "attr_reader",
    "true",
    "false",
    "nil",
    "self",
    "super",
    "and",
    "or",
    "not",
];
const PHP_KW: &[&str] = &[
    "php",
    "function",
    "class",
    "interface",
    "trait",
    "extends",
    "implements",
    "public",
    "private",
    "protected",
    "static",
    "final",
    "abstract",
    "namespace",
    "use",
    "return",
    "if",
    "elseif",
    "else",
    "switch",
    "case",
    "foreach",
    "for",
    "while",
    "do",
    "break",
    "continue",
    "try",
    "catch",
    "finally",
    "throw",
    "new",
    "echo",
    "null",
    "true",
    "false",
    "array",
    "match",
];
const SHELL_KW: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "return", "exit", "export", "local", "echo", "cd", "set", "unset", "true",
    "false", "source",
];
const PS_KW: &[&str] = &[
    "function", "param", "if", "elseif", "else", "switch", "foreach", "for", "while", "do",
    "return", "break", "continue", "try", "catch", "finally", "throw", "begin", "process", "end",
    "true", "false", "null",
];
const SQL_KW: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "INDEX",
    "VIEW",
    "DROP",
    "ALTER",
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "ON",
    "GROUP",
    "BY",
    "ORDER",
    "ASC",
    "DESC",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "DISTINCT",
    "AS",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS",
    "IN",
    "EXISTS",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DEFAULT",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "select",
    "from",
    "where",
    "insert",
    "into",
    "values",
    "update",
    "set",
    "delete",
    "create",
    "table",
    "join",
    "on",
    "group",
    "by",
    "order",
    "limit",
    "as",
    "and",
    "or",
    "not",
    "null",
    "in",
    "primary",
    "key",
];
const LUA_KW: &[&str] = &[
    "local", "function", "end", "if", "then", "elseif", "else", "for", "in", "do", "while",
    "repeat", "until", "return", "break", "and", "or", "not", "nil", "true", "false", "require",
];
const ZIG_KW: &[&str] = &[
    "const",
    "var",
    "fn",
    "pub",
    "struct",
    "enum",
    "union",
    "error",
    "return",
    "if",
    "else",
    "switch",
    "while",
    "for",
    "break",
    "continue",
    "defer",
    "errdefer",
    "try",
    "catch",
    "orelse",
    "comptime",
    "inline",
    "test",
    "true",
    "false",
    "null",
    "undefined",
    "void",
];
const SCALA_KW: &[&str] = &[
    "package",
    "import",
    "def",
    "val",
    "var",
    "class",
    "object",
    "trait",
    "case",
    "sealed",
    "extends",
    "with",
    "match",
    "if",
    "else",
    "for",
    "yield",
    "while",
    "return",
    "new",
    "true",
    "false",
    "null",
    "override",
    "private",
    "protected",
    "lazy",
    "implicit",
    "given",
    "using",
];
const ELIXIR_KW: &[&str] = &[
    "defmodule",
    "def",
    "defp",
    "defmacro",
    "do",
    "end",
    "if",
    "else",
    "unless",
    "cond",
    "case",
    "when",
    "with",
    "fn",
    "alias",
    "import",
    "require",
    "use",
    "true",
    "false",
    "nil",
    "and",
    "or",
    "not",
];
const DOCKER_KW: &[&str] = &[
    "FROM",
    "AS",
    "RUN",
    "CMD",
    "LABEL",
    "EXPOSE",
    "ENV",
    "ADD",
    "COPY",
    "ENTRYPOINT",
    "VOLUME",
    "USER",
    "WORKDIR",
    "ARG",
    "HEALTHCHECK",
    "SHELL",
    "STOPSIGNAL",
    "ONBUILD",
];
const GRAPHQL_KW: &[&str] = &[
    "query",
    "mutation",
    "subscription",
    "fragment",
    "on",
    "type",
    "input",
    "interface",
    "union",
    "enum",
    "scalar",
    "directive",
    "schema",
    "extend",
    "implements",
    "true",
    "false",
    "null",
];
const PROTO_KW: &[&str] = &[
    "syntax", "edition", "package", "import", "option", "message", "enum", "service", "rpc",
    "returns", "repeated", "optional", "required", "oneof", "map", "reserved", "true", "false",
];
const JSON_YAML_TOML_KW: &[&str] = &["true", "false", "null", "yes", "no", "on", "off"];
const MERMAID_KW: &[&str] = &[
    "flowchart",
    "graph",
    "sequenceDiagram",
    "stateDiagram",
    "classDiagram",
    "erDiagram",
    "subgraph",
    "end",
    "participant",
    "actor",
    "note",
    "over",
    "state",
    "LR",
    "RL",
    "TD",
    "TB",
    "BT",
    "loop",
    "alt",
    "else",
    "opt",
    "par",
];
const CSS_KW: &[&str] = &[
    "important",
    "media",
    "keyframes",
    "from",
    "to",
    "supports",
    "import",
    "var",
    "calc",
    "rgb",
    "rgba",
    "hsl",
    "none",
    "auto",
    "flex",
    "grid",
    "block",
    "inline",
    "solid",
    "relative",
    "absolute",
];
const EMPTY_KW: &[&str] = &[];

fn spec_for(lang: &str) -> LangSpec {
    match lang.to_ascii_lowercase().as_str() {
        "rs" | "rust" => LangSpec {
            keywords: RUST_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: true,
        },
        "js" | "javascript" | "mjs" | "cjs" | "jsx" | "ts" | "typescript" | "tsx" => LangSpec {
            keywords: JS_TS_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "py" | "python" => LangSpec {
            keywords: PY_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "c++" => LangSpec {
            keywords: C_CPP_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "cs" | "csharp" | "c#" => LangSpec {
            keywords: CSHARP_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "java" => LangSpec {
            keywords: JAVA_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "kt" | "kts" | "kotlin" => LangSpec {
            keywords: KOTLIN_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "go" | "golang" => LangSpec {
            keywords: GO_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "swift" => LangSpec {
            keywords: SWIFT_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "rb" | "ruby" => LangSpec {
            keywords: RUBY_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "php" => LangSpec {
            keywords: PHP_KW,
            line_comment: Some("//"),
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "sh" | "bash" | "zsh" | "shell" | "fish" => LangSpec {
            keywords: SHELL_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "ps1" | "powershell" | "pwsh" => LangSpec {
            keywords: PS_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => LangSpec {
            keywords: SQL_KW,
            line_comment: None,
            hash_comment: false,
            dash_comment: true,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "lua" => LangSpec {
            keywords: LUA_KW,
            line_comment: None,
            hash_comment: false,
            dash_comment: true,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "zig" => LangSpec {
            keywords: ZIG_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "scala" => LangSpec {
            keywords: SCALA_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "ex" | "exs" | "elixir" => LangSpec {
            keywords: ELIXIR_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "dockerfile" | "docker" => LangSpec {
            keywords: DOCKER_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "graphql" | "gql" => LangSpec {
            keywords: GRAPHQL_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "proto" | "protobuf" => LangSpec {
            keywords: PROTO_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "json" | "jsonc" => LangSpec {
            keywords: JSON_YAML_TOML_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "makefile" | "make"
        | "cmake" => LangSpec {
            keywords: JSON_YAML_TOML_KW,
            line_comment: None,
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "mermaid" => LangSpec {
            keywords: MERMAID_KW,
            line_comment: Some("%%"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "css" | "scss" | "sass" | "less" => LangSpec {
            keywords: CSS_KW,
            line_comment: Some("//"),
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
        "html" | "htm" | "xml" | "svg" | "vue" | "svelte" => LangSpec {
            keywords: EMPTY_KW,
            line_comment: None,
            hash_comment: false,
            dash_comment: false,
            is_diff: false,
            is_markup: true,
            is_rust: false,
        },
        "diff" | "patch" => LangSpec {
            keywords: EMPTY_KW,
            line_comment: None,
            hash_comment: false,
            dash_comment: false,
            is_diff: true,
            is_markup: false,
            is_rust: false,
        },
        _ => LangSpec {
            keywords: EMPTY_KW,
            line_comment: Some("//"),
            hash_comment: true,
            dash_comment: false,
            is_diff: false,
            is_markup: false,
            is_rust: false,
        },
    }
}

/// Tokenizes a single line of a fenced code block lazily with zero startup cost.
pub fn highlight_code_line(lang: Option<&str>, line: &str) -> Vec<CodeSpan> {
    let Some(lang) = lang else {
        return Vec::new();
    };
    let spec = spec_for(lang);
    let mut out = Vec::new();

    if spec.is_diff {
        if line.starts_with("@@") || line.starts_with("diff ") || line.starts_with("index ") {
            out.push(CodeSpan {
                range: 0..line.len(),
                kind: CodeTokenKind::DiffHeader,
            });
        } else if line.starts_with('+') && !line.starts_with("+++") {
            out.push(CodeSpan {
                range: 0..line.len(),
                kind: CodeTokenKind::DiffAdd,
            });
        } else if line.starts_with('-') && !line.starts_with("---") {
            out.push(CodeSpan {
                range: 0..line.len(),
                kind: CodeTokenKind::DiffRemove,
            });
        }
        return out;
    }

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // Line comments
        if let Some(prefix) = spec.line_comment
            && line[i..].starts_with(prefix)
        {
            out.push(CodeSpan {
                range: i..len,
                kind: CodeTokenKind::Comment,
            });
            break;
        }
        if spec.hash_comment && bytes[i] == b'#' {
            out.push(CodeSpan {
                range: i..len,
                kind: CodeTokenKind::Comment,
            });
            break;
        }
        if spec.dash_comment && line[i..].starts_with("--") {
            out.push(CodeSpan {
                range: i..len,
                kind: CodeTokenKind::Comment,
            });
            break;
        }
        if spec.is_markup && line[i..].starts_with("<!--") {
            let end = line[i..].find("-->").map(|p| i + p + 3).unwrap_or(len);
            out.push(CodeSpan {
                range: i..end,
                kind: CodeTokenKind::Comment,
            });
            i = end;
            continue;
        }
        if spec.is_markup && bytes[i] == b'<' {
            let mut j = i + 1;
            if j < len && bytes[j] == b'/' {
                j += 1;
            }
            let name_start = j;
            while j < len
                && (bytes[j].is_ascii_alphanumeric()
                    || bytes[j] == b'-'
                    || bytes[j] == b':'
                    || bytes[j] == b'_')
            {
                j += 1;
            }
            if j > name_start {
                out.push(CodeSpan {
                    range: name_start..j,
                    kind: CodeTokenKind::Keyword,
                });
                i = j;
                continue;
            }
        }

        // Strings (in Rust, avoid treating lifetimes like `'a` as an unclosed char literal)
        if bytes[i] == b'\'' && spec.is_rust {
            let mut chars = line[i + 1..].chars();
            let first = chars.next();
            let closed_end = if first == Some('\\') {
                let _escaped = chars.next();
                if chars.next() == Some('\'') {
                    Some(line.len() - chars.as_str().len())
                } else {
                    None
                }
            } else if first.is_some() && chars.next() == Some('\'') {
                Some(line.len() - chars.as_str().len())
            } else {
                None
            };
            if let Some(end) = closed_end {
                out.push(CodeSpan {
                    range: i..end,
                    kind: CodeTokenKind::String,
                });
                i = end;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' || bytes[i] == b'`' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(CodeSpan {
                range: start..i,
                kind: CodeTokenKind::String,
            });
            continue;
        }

        // Numbers
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            out.push(CodeSpan {
                range: start..i,
                kind: CodeTokenKind::Number,
            });
            continue;
        }

        // Identifiers / keywords / types / function calls
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'@' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            if word.starts_with('@') {
                out.push(CodeSpan {
                    range: start..i,
                    kind: CodeTokenKind::Type,
                });
            } else if spec.keywords.contains(&word) {
                out.push(CodeSpan {
                    range: start..i,
                    kind: CodeTokenKind::Keyword,
                });
            } else if i < len && bytes[i] == b'(' {
                out.push(CodeSpan {
                    range: start..i,
                    kind: CodeTokenKind::Function,
                });
            } else if word.len() >= 2
                && word.as_bytes()[0].is_ascii_uppercase()
                && word.bytes().any(|b| b.is_ascii_lowercase())
            {
                out.push(CodeSpan {
                    range: start..i,
                    kind: CodeTokenKind::Type,
                });
            }
            continue;
        }

        // Advance cleanly by UTF-8 char.
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_keywords_strings_and_comments() {
        let spans = highlight_code_line(Some("rust"), r#"let s = "hi"; // note"#);
        assert!(
            spans
                .iter()
                .any(|s| s.kind == CodeTokenKind::Keyword && s.range == (0..3))
        );
        assert!(spans.iter().any(|s| s.kind == CodeTokenKind::String));
        assert!(spans.iter().any(|s| s.kind == CodeTokenKind::Comment));
    }

    #[test]
    fn highlights_diff_lines() {
        assert_eq!(
            highlight_code_line(Some("diff"), "+added")[0].kind,
            CodeTokenKind::DiffAdd
        );
        assert_eq!(
            highlight_code_line(Some("diff"), "-removed")[0].kind,
            CodeTokenKind::DiffRemove
        );
        assert_eq!(
            highlight_code_line(Some("diff"), "@@ -1,2 +1,2 @@")[0].kind,
            CodeTokenKind::DiffHeader
        );
    }

    #[test]
    fn handles_rust_lifetimes_and_c_preprocessor() {
        let rust = "fn foo<'a>(x: &'a str, c: char) { let y = 'z'; }";
        let r_spans = highlight_code_line(Some("rust"), rust);
        let strings: Vec<&str> = r_spans
            .iter()
            .filter(|s| s.kind == CodeTokenKind::String)
            .map(|s| &rust[s.range.clone()])
            .collect();
        assert_eq!(strings, vec!["'z'"]);

        let c_line = "#include <stdio.h>";
        let c_spans = highlight_code_line(Some("c"), c_line);
        assert!(!c_spans.iter().any(|s| s.kind == CodeTokenKind::Comment));
        assert!(
            c_spans
                .iter()
                .any(|s| s.kind == CodeTokenKind::Keyword && &c_line[s.range.clone()] == "include")
        );
    }
}
