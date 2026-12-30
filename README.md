<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/logo-light.svg">
    <img src="assets/logo-light.svg" alt="mdfast — a fast native Markdown editor" width="360">
  </picture>

  <p><strong>A fast, native Markdown editor built with Rust.</strong></p>

  <p>
    <a href="https://github.com/NiskiSzymus/mdfast/actions/workflows/ci.yml"><img src="https://github.com/NiskiSzymus/mdfast/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
    <a href="https://github.com/NiskiSzymus/mdfast/releases/latest"><img src="https://img.shields.io/github/v/release/NiskiSzymus/mdfast?label=latest%20release" alt="Latest release"></a>
    <img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-blue.svg" alt="MIT or Apache-2.0 license">
    <img src="https://img.shields.io/badge/rust-2024%20edition-orange.svg?logo=rust" alt="Rust 2024 edition">
  </p>
</div>

mdfast is a standalone desktop editor for people who want Markdown files to stay ordinary files. It opens quickly, edits documents in a native interface, and keeps line endings and supported text encodings intact.

## Highlights

- **Native interface:** powered by GPUI Kit, with no embedded WebView.
- **Live Preview:** edit Markdown with inline formatting, headings, tables, task lists, blockquotes, and code blocks. Press `Ctrl+E` to switch between preview and raw Markdown.
- **Careful file handling:** preserves `CRLF` or `LF`, UTF-8 BOMs, Windows-1250, and ISO-8859-2. Saves are atomic, and external file changes are checked before saving.
- **Useful navigation:** tabs, a heading outline, a folder sidebar, soft wrapping, line numbers, and go-to-line.
- **Code and diagrams:** syntax highlighting for 34+ languages, plus native Mermaid and LaTeX rendering.
- **Search and export:** case-aware and regex search, Replace All with undo, and standalone HTML export.
- **Recovery:** session restore and scratch backups help protect unsaved work.
- **Whole-word mouse selection:** double-click a word, then keep holding the left button and drag to extend the selection by whole words.

## Performance

Typing p95 on a 50,000-line Markdown document, measured from the edit through synchronous view preparation. Layout and painting are excluded.

[![Windows x64 typing p95](https://raw.githubusercontent.com/NiskiSzymus/mdfast/benchmarks/Windows-x64.svg)](docs/benchmarks.md)
[![Linux x64 typing p95](https://raw.githubusercontent.com/NiskiSzymus/mdfast/benchmarks/Linux-x64.svg)](docs/benchmarks.md)
[![macOS ARM64 typing p95](https://raw.githubusercontent.com/NiskiSzymus/mdfast/benchmarks/macOS-arm64.svg)](docs/benchmarks.md)

[![Latest stable benchmark results for Windows, Linux and macOS](https://raw.githubusercontent.com/NiskiSzymus/mdfast/benchmarks/performance.svg)](https://github.com/NiskiSzymus/mdfast/releases/latest)

Open the [latest stable release](https://github.com/NiskiSzymus/mdfast/releases/latest) for the offline HTML charts, CSV, Markdown and raw JSON. See [methodology and historical measurements](docs/benchmarks.md) for the test conditions and local commands.

## Quick start

### Download a release

Get the latest packaged version from [GitHub Releases](https://github.com/NiskiSzymus/mdfast/releases/latest):

| Platform | Download |
| --- | --- |
| Windows x64 | Installer (`.exe`) or portable archive (`.zip`) |
| Linux x64 | `.tar.gz` archive |
| macOS ARM64 | `.tar.gz` archive |

The release page also includes SHA-256 checksums for the downloadable files.

Windows installs check for stable updates in the background after startup. If an update is available, it is downloaded quietly and installed after you close mdfast. To opt out, open the Command Palette (`Ctrl+Shift+P`) and choose **Settings: Toggle Automatic Updates**.

### Optional AI Bridge

To open agent-generated plans in the same editor window, check **Install MDFast AI Bridge** during Windows setup or run the separate AI installer later. Portable builds include the companion only in the `-ai` archive. Open **AI Integrations** in the status bar to connect Codex, Claude Code, Antigravity or another local MCP client.

Documents open on request by default. You can enable automatic opening and plan reviews separately. See the [installation and review guide](docs/ai-bridge.md) for permissions, recovery, removal and source builds.

### Build from source

You need the [Rust toolchain](https://www.rust-lang.org/tools/install) with support for the Rust 2024 edition. Linux builds also need the system libraries listed in the [CI workflow](.github/workflows/ci.yml).

```bash
git clone https://github.com/NiskiSzymus/mdfast.git
cd mdfast
cargo build --release -p md-app
```

Run the app, optionally opening one or more Markdown files:

```bash
# Windows PowerShell
.\target\release\mdfast.exe README.md

# Linux or macOS
./target/release/mdfast README.md
```

To run the workspace test suite:

```bash
cargo test --workspace --locked
```

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+T` / `Ctrl+O` / `Ctrl+W` | New / open / close tab |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As |
| `Ctrl+E` | Toggle Live Preview / raw Markdown |
| `Ctrl+F` / `Ctrl+H` | Find / Find and Replace |
| `F3` / `Shift+F3` | Next / previous search match |
| `Ctrl+Shift+P` | Open the Command Palette |
| `Ctrl+Shift+O` | Toggle the heading outline |
| `Ctrl+Shift+E` | Toggle the folder sidebar |
| `Ctrl+G` | Go to line |
| `Alt+Z` / `Alt+L` | Toggle soft wrap / line numbers |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |

## Workspace

| Crate | Purpose |
| --- | --- |
| [`md-core`](crates/md-core) | Document buffers, encoding and line-ending preservation, history, parsing, and file I/O |
| [`md-ipc`](crates/md-ipc) | Cross-platform single-instance communication |
| [`md-bridge`](crates/md-bridge) | Local editor and companion messages |
| [`md-mcp`](crates/md-mcp) | Optional MCP companion, client setup, reviews and local history |
| [`md-editor`](crates/md-editor) | Editor UI, highlighting, Live Preview, Mermaid and LaTeX rendering, and HTML export |
| [`md-app`](crates/md-app) | Desktop application, tabs, sidebars, session recovery, and file watching |

## Platform builds

The CI workflow builds and tests on Windows, Linux, and macOS. Tagged releases are built for Windows x64, Linux x64, and macOS ARM64 by the [release workflow](.github/workflows/release.yml).

## Contributing

See the [contribution guide](CONTRIBUTING.md) and [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities using the [security policy](SECURITY.md).

## License

The workspace is dual-licensed under `MIT OR Apache-2.0`, as declared in the root  `Cargo.toml`.

See [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE) for the full license texts.
