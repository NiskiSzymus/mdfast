<p>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/logo-light.svg">
    <img alt="mdfast" src="assets/logo-light.svg" height="56">
  </picture>
</p>

Fast, standalone, native Markdown editor written in **Rust + GPUI Kit** (zero WebView, zero vault lock-in, exact `CRLF`/`LF` and encoding fidelity).

## Features
- **File-first speed:** Single native binary (~16.9 MB), DirectX 11 / Metal / Vulkan rendering via `gpui-kit = "1"` (`gpui-pre` lean profile), single-instance IPC via OS named pipes / Unix domain sockets.
- **Lossless document core (`md-core`):** `crop::Rope` UTF-8 byte buffer, $O(1)$ snapshots, locked `CRLF`/`LF` preservation, UTF-8 BOM + **Windows-1250** / **ISO-8859-2** detection & strict round-trip encoding (`encoding_rs`), transactional Undo/Redo with 400 ms coalescing, atomic temp-file saves.
- **Inline Live Preview (`Ctrl+E`):** Active-line syntax reveal, scaled headings (`H1`–`H6`), emphasis/bold/strikethrough, inline code pills, safe `Ctrl+Click` links, blockquotes, horizontal rules, right-click task checkboxes (`[ ]`/`[x]`), aligned GFM tables, and ordered lists. Remote images default to click-to-load for privacy.
- **Extended code highlighting:** Zero-startup-cost tokenizer covering 34+ languages (Rust, JS/TS/TSX, Python, C/C++, C#, Java, Kotlin, Go, Swift, Ruby, PHP, Shell, PowerShell, SQL, Lua, Zig, Scala, Elixir, Dockerfile, Diff, GraphQL, Protobuf, HTML/XML, CSS, JSON/TOML/YAML, Mermaid).
- **Zero-WebView native LaTeX & Mermaid:** Lazily rendered via `resvg` + `tiny-skia` into cached BGRA GPU textures (`flowchart`/`graph`, `sequenceDiagram`, `stateDiagram`, display `$$...$$` fractions, inline `$...$` Unicode math).
- **Productivity tools:** Heading Outline (`Ctrl+Shift+O`), Command Palette (`Ctrl+Shift+P`), lazy Folder Tree (`Ctrl+Shift+E`), Find/Replace with case & regex (`Ctrl+F` / `Ctrl+H`), Notepad++-style session restore & scratch backups, non-destructive external file watcher, standalone HTML export, Windows `.md` association scripts.

## Workspace Layout
- `crates/md-core` — Pure Rust document buffer, encoding/EOL preservation, history, incremental `tree-sitter-md` engine, atomic I/O.
- `crates/md-ipc` — Cross-platform single-instance local socket client/server (`interprocess`).
- `crates/md-editor` — GPUI theme, background highlighter, Live Preview projection, code tokenizer, native Mermaid/LaTeX SVG renderers, HTML exporter, custom `EditorCanvas` element.
- `crates/md-app` — `mdfast` desktop binary (window, tabs, sidebars, command palette, session restore, file watcher).

## Key Shortcuts
| Shortcut | Action |
| --- | --- |
| `Ctrl+T` / `Ctrl+O` / `Ctrl+W` | New / Open / Close tab |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As (atomic) |
| `Ctrl+E` | Toggle Live Preview / Raw mode |
| `Ctrl+F` / `Ctrl+H` | Find / Find & Replace (regex + case) |
| `Ctrl+Shift+P` | Command Palette (incl. encoding reload & HTML export) |
| `Ctrl+Shift+O` | Toggle Heading Outline |
| `Ctrl+Shift+E` | Toggle Lazy Folder Sidebar |
| `Alt+Z` / `Alt+L` | Toggle Soft Wrap / Line Numbers |

## Build & Run
```powershell
cargo test --workspace
cargo build --release -p md-app
.\target\release\mdfast.exe --startup-stats path\to\file.md
```

For Windows Explorer context menu & `.md` Open-With registration (current user):
```powershell
.\packaging\windows\register-md-association.ps1
```

## Measured Benchmarks (Windows, `--release`)
- **Binary size:** ~16.9 MB (measured: 17,739,776 bytes)
- **Idle RAM:** 59.66 MB WorkingSet on empty tab (`68.53 MB` PrivateBytes); 65.14 MB WorkingSet with `README.md` open (`72.91 MB` PrivateBytes), vs 250–600 MB+ for Electron editors
- **50k-line document (`bench_50k`):** load `2.44 ms`, rope edit `p50 = 4.90 µs` (`p95 = 10.2 µs`), $O(1)$ snapshot `0.20 µs` *(files `>512 KB` use prefix 64 KB + fast line-local highlighting in `HighlightWorker`)*
- **App Frame 1 overhead:** `2.22 ms` (`kit_init` `0.36 ms` + `window_cb → frame1` `1.86 ms`); total cold start `338.33 ms` (`gpui_platform_windows` DX11/`runtime_shaders` init takes `284.74 ms`)
