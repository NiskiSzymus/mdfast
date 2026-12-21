# mdfast audit follow-up

**21 December 2026 · Windows · Rust 1.100.1 · baseline `97579bd`**

All three critical failures from the audit now have passing regression tests. The complete change set is on the local branch `bugfix/audit-round3-fixes`. The branch includes the preceding five topic branches. The original `main` branch is unchanged.

## Critical fixes

| Failure | Change | Regression evidence |
|---|---|---|
| Empty and trailing lines could panic on Down or End | [Navigation](crates/md-editor/src/editor_view/navigation.rs) and painting count the virtual cursor row. Only physical rows are read from the rope. | Empty text, a separator alone, ordinary text, and final LF or CRLF all support movement, selection and End. |
| Backspace and Delete could split CRLF | Cursor steps, word boundaries and selection respect CRLF. Search excludes regex matches that would split the pair. | Both deletion directions joined lines. Saving after the edit, Undo and Redo preserved the expected bytes, including the UTF-8 BOM and final CRLF. |
| Failed session writes could invalidate the last recovery point | [Session storage](crates/md-app/src/session.rs#L140) stages new draft files, replaces the manifest, then retires the previous drafts. The application records success only after completion, retries errors and blocks exit if unsaved changes remain unprotected. | Simulated draft and manifest failures preserved the old files. A separate Windows test held a real lock on the manifest, verified the previous JSON and draft, released the lock and successfully retried. |

## Other findings

| Area | Result |
|---|---|
| Reload and encoding | File-backed edits require a Save, Discard or Cancel decision. Both reload paths preserve the current buffer if reading the replacement fails. An untitled document can change encoding in place. |
| Undo and recovery | [History](crates/md-core/src/history.rs) tracks saved revisions, line endings and encoding. Undoing back to the saved revision clears the modified flag. Recovery preserves mixed separators and a leading U+FEFF. A cleared document still needs close confirmation and a zero-byte backup. |
| Search and replacement | [Search](crates/md-editor/src/editor_view/search.rs) tracks document versions and refreshes after separator and checkbox changes. The 10,000-result display cap remains. A literal or regex Replace All applied 10,001 replacements in one transaction. One Undo restored text and selection. |
| External saves | [File saving](crates/md-core/src/document.rs#L211) compares the current file fingerprint with the last known disk version immediately before replacement. The watcher no longer ignores events for two seconds. A conflict offers Reload or Save As. |
| Duplicate tabs | [Session restore](crates/md-app/src/main.rs#L843) reuses the clean CLI tab for a matching draft. If both have edits, the recovered draft becomes an untitled copy. Save As refuses a destination owned by another open tab. |
| Launch and packaging | [IPC](crates/md-ipc/src/lib.rs) resolves paths in the sender. A second process launched in a different directory verified the resulting path. The Windows script checks its own directory first, then the repository build. CI and release workflows check the portable layout. |
| HTML export | [HTML output](crates/md-editor/src/export_html.rs) retains inline images, surrounding text, formatting and custom ordered-list starts. Inline and standalone images use the same URL checks. |
| Idle work | The polling loop can use the 150 ms idle interval before fonts are requested. Active work or loading fonts uses 16 ms. Inactive tabs no longer keep the loop busy. The interval decision is unit-tested. |
| Maintainability | Search, navigation and session file writes now live in separate modules. Formatting has a dedicated commit and a Linux CI check. |

## Performance

The [new benchmark](crates/md-editor/examples/bench_preview.rs) uses the audit fixture of 50,000 lines and 3,445,501 bytes. Each series starts with a new buffer and inserts one character near the middle 31 times. The timer measures word counting and Live Preview canvas preparation after each edit. It excludes drawing, input dispatch, GPU work and disk I/O.

| Metric | Original audit, four series | Follow-up, two runs of four series |
|---|---:|---:|
| Median time per series | 16.1–19.5 ms | 13.9–32.9 µs |
| 95th percentile per series | 19.9–23.8 ms | 18.0–249.4 µs |
| First preparation in each series | Not recorded separately | 19.3–24.5 ms |

The improvement applies to repeated plain-text edits. Word counts update from the affected rows in the previous and current rope snapshots. The block index can be reused for a single ordinary edit outside indexed blocks. Structural edits, changes to row count and missed revisions can still trigger a full rebuild. The first preparation remains comparatively expensive and is reported separately because the 95th percentile can hide it.

## Verification

| Local check | Result |
|---|---|
| `cargo test --workspace --locked --offline` | 78 passed, 0 failed. The baseline had 59. The final breakdown is 10 app, 17 core, 47 editor and 4 IPC tests. |
| `cargo clippy --workspace --all-targets --locked --offline -- -D warnings` | Passed |
| `cargo fmt --all -- --check` and `git diff --check main..HEAD` | Passed |
| `cargo build --release --locked --offline -p md-app` | Passed. The Windows binary was 18,056,704 bytes. |
| `mdfast.exe --benchmark-frame1 README.md` | Reached the first frame and exited automatically. This mode disables session persistence and IPC. |
| `cargo run --release --locked --offline -p md-editor --example bench_preview` | Completed. Measurements appear above. |
| [Windows package test](packaging/windows/test-zip-association.ps1) | Passed with the simulated layout and a ZIP containing the release binary. The script resolved the executable outside the repository without changing registry entries. |

## Branch and commit guide

Each row builds on the one above it. Commit ranges below include both endpoints. Reviewing the final branch against `main` covers the entire change set.

| Local branch | Commits | Scope |
|---|---|---|
| `bugfix/editor-and-session-integrity` | `0352646` through `a398b2d` | Cursor rows, CRLF, session writes, exact recovery |
| `fix/document-transactions` | `06dcf5d` through `66d8c1f` | History, match positions, atomic replacement |
| `fix/file-conflicts-and-reload` | `fdb177c` through `7297e37` | Reload decisions, disk conflicts, draft reconciliation |
| `bugfix/export-and-launch` | `ba1ae75` through `9a9f864` | HTML, IPC and portable Windows packaging |
| `perf/live-preview-and-idle` | `4be1509` through `4e64c36` | Polling, incremental word count, preview index and benchmark |
| `bugfix/audit-round3-fixes` | `148a9cf` through this report | Checkbox search, module split, formatting, CI, Windows lock and saved-byte tests |

## Remaining limits

- The local verification covered Windows. Linux, macOS, interactive GUI workflows, real registry installation and OS-level idle wakeups were not measured. The first-frame check covers startup only.
- Disk comparison reads the file again. A separate process could still change it between the final check and rename. Drafts created before disk fingerprints were recorded require Save As or an explicit reload if the original file cannot be verified.
- The release binary and ZIP are local verification artifacts. No branch was pushed, merged into `main`, tagged or published.
