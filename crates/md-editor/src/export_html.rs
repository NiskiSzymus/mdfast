use crate::escape_xml as escape_html;
use crate::image_cache::parse_line_images;
use crate::latex::render_math_svg;
use crate::live_preview::{
    BlockGroupKind, LineKind, LiveBlockIndex, LiveStyleRole, classify_line, project_inline_line,
};
use crate::mermaid::render_mermaid_svg;
use crate::read_rope_line_into;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMode {
    None,
    Bullet,
    Task,
}

/// Exports a Markdown document to a standalone HTML5 page with inline CSS,
/// GFM tables, task lists, real links, embedded Mermaid SVGs, and display LaTeX SVGs.
pub fn export_markdown_to_html(title: &str, rope: &crop::Rope, is_dark: bool) -> String {
    let index = LiveBlockIndex::build(rope, 0);
    let total = rope.line_len();
    let mut body = String::with_capacity(rope.byte_len().saturating_mul(2));
    let mut line_idx = 0usize;
    let mut list_mode = ListMode::None;
    let mut in_code_fence = false;
    let mut buf = String::new();

    let close_list = |out: &mut String, mode: &mut ListMode| {
        if *mode != ListMode::None {
            out.push_str("</ul>\n");
            *mode = ListMode::None;
        }
    };

    while line_idx < total {
        read_rope_line_into(rope, line_idx, &mut buf);

        let kind = classify_line(line_idx, &buf, &index);
        match kind {
            LineKind::Heading {
                level,
                content_start,
            } => {
                close_list(&mut body, &mut list_mode);
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!("<h{level}>{inner}</h{level}>\n"));
                line_idx += 1;
            }
            LineKind::HorizontalRule => {
                close_list(&mut body, &mut list_mode);
                body.push_str("<hr/>\n");
                line_idx += 1;
            }
            LineKind::Blockquote { content_start, .. } => {
                close_list(&mut body, &mut list_mode);
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!("<blockquote>{inner}</blockquote>\n"));
                line_idx += 1;
            }
            LineKind::BulletList { content_start, .. } => {
                if list_mode != ListMode::Bullet {
                    close_list(&mut body, &mut list_mode);
                    body.push_str("<ul>\n");
                    list_mode = ListMode::Bullet;
                }
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!("<li>{inner}</li>\n"));
                line_idx += 1;
            }
            LineKind::TaskItem {
                checked,
                content_start,
                ..
            } => {
                if list_mode != ListMode::Task {
                    close_list(&mut body, &mut list_mode);
                    body.push_str("<ul class=\"tasks\">\n");
                    list_mode = ListMode::Task;
                }
                let attr = if checked { " checked" } else { "" };
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!(
                    "<li><input type=\"checkbox\" disabled{attr}/> {inner}</li>\n"
                ));
                line_idx += 1;
            }
            LineKind::CodeOpen { language } => {
                close_list(&mut body, &mut list_mode);
                let cls = language
                    .as_deref()
                    .map(|l| format!(" class=\"language-{}\"", escape_html(l)))
                    .unwrap_or_default();
                body.push_str(&format!("<pre><code{cls}>"));
                in_code_fence = true;
                line_idx += 1;
            }
            LineKind::CodeClose => {
                if in_code_fence {
                    body.push_str("</code></pre>\n");
                    in_code_fence = false;
                }
                line_idx += 1;
            }
            LineKind::CodeBody { .. } => {
                body.push_str(&escape_html(&buf));
                body.push('\n');
                line_idx += 1;
            }
            LineKind::MermaidLine {
                group_idx,
                is_first,
            } => {
                if is_first {
                    close_list(&mut body, &mut list_mode);
                    let group = &index.groups[group_idx];
                    let src = collect_lines(rope, group.start_line + 1, group.end_line.saturating_sub(1));
                    if let Some(svg) = render_mermaid_svg(&src, is_dark) {
                        body.push_str(&format!("<div class=\"diagram\">{svg}</div>\n"));
                    } else {
                        body.push_str(&format!(
                            "<pre><code class=\"language-mermaid\">{}</code></pre>\n",
                            escape_html(&src)
                        ));
                    }
                    line_idx = group.end_line + 1;
                } else {
                    line_idx += 1;
                }
            }
            LineKind::MathLine {
                group_idx,
                is_first,
            } => {
                if is_first {
                    close_list(&mut body, &mut list_mode);
                    let group = &index.groups[group_idx];
                    let src = if group.start_line == group.end_line {
                        buf.trim().trim_matches('$').trim().to_owned()
                    } else {
                        collect_lines(rope, group.start_line + 1, group.end_line.saturating_sub(1))
                    };
                    let svg = render_math_svg(&src, is_dark);
                    body.push_str(&format!("<div class=\"math\">{svg}</div>\n"));
                    line_idx = group.end_line + 1;
                } else {
                    line_idx += 1;
                }
            }
            LineKind::TableRow {
                group_idx,
                cells,
                is_header,
                is_separator,
            } => {
                close_list(&mut body, &mut list_mode);
                let group = &index.groups[group_idx];
                if is_header {
                    body.push_str("<table><thead><tr>");
                    for cell in &cells {
                        body.push_str(&format!("<th>{}</th>", render_inline_html(cell, 0)));
                    }
                    body.push_str("</tr></thead><tbody>\n");
                } else if !is_separator {
                    body.push_str("<tr>");
                    for cell in &cells {
                        body.push_str(&format!("<td>{}</td>", render_inline_html(cell, 0)));
                    }
                    body.push_str("</tr>\n");
                }
                if line_idx == group.end_line
                    && matches!(group.kind, BlockGroupKind::Table { .. })
                {
                    body.push_str("</tbody></table>\n");
                }
                line_idx += 1;
            }
            LineKind::Normal => {
                close_list(&mut body, &mut list_mode);
                if buf.trim().is_empty() {
                    body.push('\n');
                } else if let Some(images_html) = render_image_line_html(&buf) {
                    body.push_str(&images_html);
                } else {
                    let inner = render_inline_html(&buf, 0);
                    body.push_str(&format!("<p>{inner}</p>\n"));
                }
                line_idx += 1;
            }
        }
    }
    close_list(&mut body, &mut list_mode);
    if in_code_fence {
        body.push_str("</code></pre>\n");
    }

    let (bg, fg, border, code_bg, link_fg) = if is_dark {
        ("#181a1e", "#dbe0e8", "#2b2f36", "#1d2026", "#58a6ff")
    } else {
        ("#ffffff", "#1f2328", "#d8dde4", "#f6f8fa", "#0969da")
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1"/>
<title>{escaped_title}</title>
<style>
  body {{ max-width: 820px; margin: 2rem auto; padding: 0 1.25rem; font: 15px/1.6 system-ui, -apple-system, Segoe UI, sans-serif; background: {bg}; color: {fg}; }}
  h1, h2 {{ border-bottom: 1px solid {border}; padding-bottom: 0.25rem; }}
  code {{ font-family: Consolas, Menlo, monospace; background: {code_bg}; padding: 0.1em 0.35em; border-radius: 4px; font-size: 0.92em; }}
  pre {{ background: {code_bg}; border: 1px solid {border}; border-radius: 6px; padding: 0.85rem 1rem; overflow-x: auto; }}
  pre code {{ background: none; padding: 0; }}
  blockquote {{ margin: 0.75rem 0; padding: 0.25rem 1rem; border-left: 3px solid {border}; opacity: 0.85; }}
  table {{ border-collapse: collapse; margin: 1rem 0; }}
  th, td {{ border: 1px solid {border}; padding: 0.4rem 0.75rem; text-align: left; }}
  th {{ background: {code_bg}; }}
  ul.tasks {{ list-style: none; padding-left: 0.25rem; }}
  hr {{ border: none; border-top: 1px solid {border}; margin: 1.5rem 0; }}
  a {{ color: {link_fg}; }}
  img {{ max-width: 100%; height: auto; border-radius: 6px; vertical-align: middle; }}
  .diagram, .math, .images {{ margin: 1rem 0; overflow-x: auto; }}
</style>
</head>
<body>
{body}
</body>
</html>
"#,
        escaped_title = escape_html(title),
    )
}

fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with('#')
        || lower.starts_with('/')
        || lower.starts_with("./")
        || lower.starts_with("../")
    {
        return true;
    }
    // Reject unknown schemes such as `javascript:` or `data:`.
    !lower.split_once(':').is_some_and(|(scheme, _)| {
        scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    })
}

fn render_image_line_html(raw: &str) -> Option<String> {
    let imgs = parse_line_images(raw);
    if imgs.is_empty() {
        return None;
    }
    let rendered: Vec<String> = imgs
        .into_iter()
        .filter_map(|img| {
            if !is_safe_url(&img.url) {
                return None;
            }
            let tag = format!(
                "<img src=\"{}\" alt=\"{}\"/>",
                escape_html(&img.url),
                escape_html(&img.alt)
            );
            Some(match img.link.filter(|l| is_safe_url(l)) {
                Some(href) => format!("<a href=\"{}\">{tag}</a>", escape_html(&href)),
                None => tag,
            })
        })
        .collect();
    if rendered.is_empty() {
        None
    } else {
        Some(format!("<p class=\"images\">{}</p>\n", rendered.join(" ")))
    }
}

fn render_inline_html(raw: &str, content_start: usize) -> String {
    let map = project_inline_line(raw, content_start);
    let text = &map.display_text;
    if map.spans.is_empty() {
        return escape_html(text);
    }

    let mut out = String::with_capacity(text.len() + 32);
    let mut cursor = 0usize;
    let mut spans = map.spans.clone();
    spans.sort_by_key(|s| s.range.start);

    for span in spans {
        if span.range.start < cursor || span.range.start >= span.range.end {
            continue;
        }
        out.push_str(&escape_html(&text[cursor..span.range.start]));
        let chunk = escape_html(&text[span.range.start..span.range.end]);
        let wrapped = match span.role {
            LiveStyleRole::Code => format!("<code>{chunk}</code>"),
            LiveStyleRole::Link => {
                let raw_label_start = map.display_to_doc_offset(span.range.start);
                let url = extract_link_url(raw, raw_label_start);
                match url.filter(|u| is_safe_url(u)) {
                    Some(href) => format!("<a href=\"{}\">{chunk}</a>", escape_html(href)),
                    None => format!("<span class=\"link\">{chunk}</span>"),
                }
            }
            LiveStyleRole::Math => format!("<span class=\"math-inline\">{chunk}</span>"),
            _ if span.bold && span.italic => format!("<strong><em>{chunk}</em></strong>"),
            _ if span.bold => format!("<strong>{chunk}</strong>"),
            _ if span.italic => format!("<em>{chunk}</em>"),
            _ if span.strike => format!("<del>{chunk}</del>"),
            _ => chunk,
        };
        out.push_str(&wrapped);
        cursor = span.range.end;
    }
    out.push_str(&escape_html(&text[cursor..]));
    out
}

fn extract_link_url(raw: &str, label_start: usize) -> Option<&str> {
    let tail = raw.get(label_start..)?;
    let close_bracket = tail.find("](")?;
    let url_start = close_bracket + 2;
    let rest = &tail[url_start..];
    let close_paren = rest.find(')')?;
    Some(rest[..close_paren].trim())
}

fn collect_lines(rope: &crop::Rope, start: usize, end: usize) -> String {
    let mut out = String::new();
    let mut line = String::new();
    let max = rope.line_len().saturating_sub(1);
    for idx in start..=end.min(max) {
        read_rope_line_into(rope, idx, &mut line);
        out.push_str(&line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_headings_tables_links_lists_and_unclosed_fences() {
        let md = "\
# Title

See [docs](https://example.com) and [bad](javascript:alert(1)).

- bullet
- [x] task

| A | B |
| --- | --- |
| 1 | 2 |

```mermaid
flowchart LR
  A --> B
```

```rust
let unclosed = 1;
";
        let rope = crop::Rope::from(md);
        let html = export_markdown_to_html("Test", &rope, true);
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<a href=\"https://example.com\">docs</a>"));
        assert!(!html.contains("javascript:"));
        assert!(html.contains("<ul>\n<li>bullet</li>\n</ul>\n<ul class=\"tasks\">"));
        assert!(html.contains("<table><thead><tr><th>A</th><th>B</th></tr></thead>"));
        assert!(html.contains("<svg"));
        assert!(html.contains("</code></pre>"));
    }

    #[test]
    fn exports_standalone_and_linked_images_safely() {
        let md = "\
![Logo](assets/logo.png)

[![CI](https://img.shields.io/badge/ci-ok-green)](https://github.com/a/b)

![Bad](javascript:alert(1))
";
        let rope = crop::Rope::from(md);
        let html = export_markdown_to_html("Images", &rope, false);
        assert!(html.contains("<img src=\"assets/logo.png\" alt=\"Logo\"/>"));
        assert!(html.contains(
            "<a href=\"https://github.com/a/b\"><img src=\"https://img.shields.io/badge/ci-ok-green\" alt=\"CI\"/></a>"
        ));
        assert!(!html.contains("javascript:"));
    }
}
