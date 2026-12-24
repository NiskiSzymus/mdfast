# Contributing to mdfast

Thanks for your interest in improving mdfast. Small, focused changes are easier to review and maintain.

## Getting started

Install the [Rust toolchain](https://www.rust-lang.org/tools/install) with support for the Rust 2024 edition. Linux builds also need the system packages listed in the [CI workflow](.github/workflows/ci.yml).

```bash
git clone https://github.com/NiskiSzymus/mdfast.git
cd mdfast
cargo build --locked -p md-app
```

Run the development build with an optional Markdown file.

```bash
cargo run --locked -p md-app -- path/to/file.md
```

## Project layout

| Crate | Purpose |
| --- | --- |
| `md-core` | Document buffers, parsing, encoding, history, and file I/O |
| `md-ipc` | Single-instance communication |
| `md-editor` | Editor UI, highlighting, preview, rendering, and HTML export |
| `md-app` | Desktop application, tabs, session recovery, and file watching |

## Checks

Run the checks used by CI before opening a pull request.

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

On Windows, the [portable package check](packaging/windows/test-zip-association.ps1) also verifies executable lookup. CI runs workspace tests on Windows, Linux, and macOS.

Add regression tests for bug fixes. Changes to document handling should consider line endings, encodings, undo, and recovery. Include measurements when changing performance-sensitive paths.

## Pull requests

Create a branch for each focused change and use clear commit messages in English. Describe the behavior changed, the reason for the change, and the checks you ran in the pull request.

All participants are expected to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

By submitting a contribution, you agree to license it under the project's `MIT OR Apache-2.0` terms. Make sure you have the right to contribute the material.

For security issues, follow the [security policy](SECURITY.md).
