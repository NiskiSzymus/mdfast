# mdfast help

This built-in tab is read-only. Press `Ctrl+E` to inspect the raw Markdown source, or `Ctrl+Shift+S` to save a copy to disk.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `F1` | Open this help tab |
| `Ctrl+T` | New tab |
| `Ctrl+O` | Open file |
| `Ctrl+S` | Save |
| `Ctrl+Shift+S` | Save as (atomic write) |
| `Ctrl+W` | Close tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous tab |
| `Ctrl+E` | Toggle Live Preview / Raw mode |
| `Ctrl+Backspace` / `Ctrl+Delete` | Delete by word to the left / right in any text field |
| `Ctrl+F` | Find (supports case sensitivity and regex) |
| `Ctrl+H` | Find and replace |
| `F3` / `Shift+F3` | Next / previous match |
| `Ctrl+Shift+P` | Open Command Palette |
| `Ctrl+Shift+O` | Toggle heading outline |
| `Ctrl+Shift+E` | Toggle folder sidebar |
| `Alt+Z` | Toggle soft wrap |
| `Alt+L` | Toggle line numbers |
| `Ctrl+G` | Go to line |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset font size |
| `Ctrl+Z` | Undo |
| `Ctrl+Y` / `Ctrl+Shift+Z` | Redo |
| `Ctrl+B` / `Ctrl+I` / `Ctrl+K` | Bold / italic / insert link |
| `Tab` / `Shift+Tab` | Insert four spaces or indent selected lines / remove one indent |
| `Ctrl+A` / `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Select all / Copy / Cut / Paste |
| `Ctrl+Q` | Quit |

## Mouse actions

- Middle-click a tab to close it.
- Double-click a word to select it. Hold the left mouse button on the second click and drag in either direction to select whole words, even across lines.
- Right-click in Live Preview to exit active-line syntax reveal.
- Right-click `[ ]` or `[x]` in editable Live Preview tabs to toggle task checkboxes.
- `Ctrl+Click` a link to open URLs in your browser or local `.md` files in a new tab.
- Drag and drop files or folders onto the window to open them.

## Command Palette extras

Press `Ctrl+Shift+P` for actions without a dedicated shortcut:

- Export active tab to standalone HTML.
- Reopen file as UTF-8, Windows-1250, or ISO-8859-2.
- Toggle line endings between `CRLF` and `LF`.
- Switch remote images between auto-load and click-to-load.

## Markdown preview reference

Inline styles: **bold**, *italic*, ~~strikethrough~~, `inline code`, and [links](https://commonmark.org).

> Blockquotes render with a vertical accent bar in Live Preview.

- [x] Read-only help tab (`F1`)
- [ ] Save a copy with `Ctrl+Shift+S` if you want to edit these notes

```rust
fn hello() {
    println!("Syntax highlighting works across fenced code blocks.");
}
```

Math: inline $E = mc^2$ and display equations:

$$
\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}
$$

```mermaid
flowchart LR
    Edit["Edit Markdown"] --> Live["Live Preview (Ctrl+E)"]
    Live --> Export["Export HTML"]
```
