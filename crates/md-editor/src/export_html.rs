use crate::code_highlight::{CodeTokenKind, highlight_code_line};
use crate::escape_xml as escape_html;
use crate::image_cache::{InlineSegment, ParsedImage, parse_line_images, split_inline_segments};
use crate::latex::render_math_svg;
use crate::live_preview::{
    BlockGroupKind, LineKind, LiveBlockIndex, LiveStyleRole, classify_line, extract_link_url,
    is_safe_url, project_inline_line,
};
use crate::mermaid::render_mermaid_svg;
use crate::read_rope_line_into;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListMode {
    None,
    Bullet,
    Ordered,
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
    let mut code_lang: Option<String> = None;
    let mut buf = String::new();

    let close_list = |out: &mut String, mode: &mut ListMode| {
        match *mode {
            ListMode::None => {}
            ListMode::Ordered => out.push_str("</ol>\n"),
            ListMode::Bullet | ListMode::Task => out.push_str("</ul>\n"),
        }
        *mode = ListMode::None;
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
            LineKind::OrderedList {
                content_start,
                number,
                ..
            } => {
                if list_mode != ListMode::Ordered {
                    close_list(&mut body, &mut list_mode);
                    let start = number
                        .trim_end_matches(['.', ')'])
                        .parse::<u32>()
                        .unwrap_or(1);
                    if start == 1 {
                        body.push_str("<ol>\n");
                    } else {
                        body.push_str(&format!("<ol start=\"{start}\">\n"));
                    }
                    list_mode = ListMode::Ordered;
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
                code_lang = language;
                in_code_fence = true;
                line_idx += 1;
            }
            LineKind::CodeClose => {
                if in_code_fence {
                    body.push_str("</code></pre>\n");
                    in_code_fence = false;
                    code_lang = None;
                }
                line_idx += 1;
            }
            LineKind::CodeBody { .. } => {
                body.push_str(&render_code_line_html(&buf, code_lang.as_deref()));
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
                    let src =
                        collect_lines(rope, group.start_line + 1, group.end_line.saturating_sub(1));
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
                if line_idx == group.end_line && matches!(group.kind, BlockGroupKind::Table { .. })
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

    let (bg, fg, border, code_bg, link_fg, kw, str_c, cmt, num, typ, fun, add_c, rem_c) = if is_dark
    {
        (
            "#181a1e", "#dbe0e8", "#2b2f36", "#1d2026", "#58a6ff", "#ff7b72", "#a5d6ff", "#768390",
            "#79c0ff", "#ffa657", "#d2a8ff", "#7ee787", "#ffa198",
        )
    } else {
        (
            "#ffffff", "#1f2328", "#d8dde4", "#f6f8fa", "#0969da", "#cf222e", "#0a3069", "#6e7781",
            "#0550ae", "#953800", "#6639ba", "#116329", "#82071e",
        )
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
  .tok-kw {{ color: {kw}; }}
  .tok-str {{ color: {str_c}; }}
  .tok-cmt {{ color: {cmt}; font-style: italic; }}
  .tok-num {{ color: {num}; }}
  .tok-type {{ color: {typ}; }}
  .tok-fn {{ color: {fun}; }}
  .tok-add {{ color: {add_c}; }}
  .tok-rem {{ color: {rem_c}; }}
  .tok-hdr {{ color: {num}; font-weight: 600; }}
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

fn render_code_line_html(line: &str, lang: Option<&str>) -> String {
    let spans = highlight_code_line(lang, line);
    if spans.is_empty() {
        return escape_html(line);
    }
    let mut out = String::with_capacity(line.len() + spans.len() * 24);
    let mut cursor = 0usize;
    for span in spans {
        if span.range.start < cursor
            || span.range.start >= span.range.end
            || span.range.end > line.len()
        {
            continue;
        }
        out.push_str(&escape_html(&line[cursor..span.range.start]));
        let cls = match span.kind {
            CodeTokenKind::Keyword => "tok-kw",
            CodeTokenKind::String => "tok-str",
            CodeTokenKind::Comment => "tok-cmt",
            CodeTokenKind::Number => "tok-num",
            CodeTokenKind::Type => "tok-type",
            CodeTokenKind::Function => "tok-fn",
            CodeTokenKind::DiffAdd => "tok-add",
            CodeTokenKind::DiffRemove => "tok-rem",
            CodeTokenKind::DiffHeader => "tok-hdr",
            CodeTokenKind::Operator => "",
        };
        let chunk = escape_html(&line[span.range.start..span.range.end]);
        if cls.is_empty() {
            out.push_str(&chunk);
        } else {
            out.push_str(&format!("<span class=\"{cls}\">{chunk}</span>"));
        }
        cursor = span.range.end;
    }
    out.push_str(&escape_html(&line[cursor..]));
    out
}

fn render_image_line_html(raw: &str) -> Option<String> {
    let imgs = parse_line_images(raw);
    if imgs.is_empty() {
        return None;
    }
    let rendered: Vec<String> = imgs.into_iter().filter_map(render_image).collect();
    if rendered.is_empty() {
        None
    } else {
        Some(format!("<p class=\"images\">{}</p>\n", rendered.join(" ")))
    }
}

fn render_image(img: ParsedImage) -> Option<String> {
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
}

fn render_inline_html(raw: &str, content_start: usize) -> String {
    if let Some(segments) = split_inline_segments(&raw[content_start..]) {
        return segments
            .into_iter()
            .map(|seg| match seg {
                InlineSegment::Text(text) => render_text(&text, 0),
                InlineSegment::Image(img) => render_image(img).unwrap_or_default(),
            })
            .collect();
    }
    render_text(raw, content_start)
}

fn render_text(raw: &str, content_start: usize) -> String {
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
                    Some(href) => format!("<a href=\"{}\">{chunk}</a>", escape_html(&href)),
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

1. first
2. second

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
        assert!(html.contains("<ol>\n<li>first</li>\n<li>second</li>\n</ol>"));
        assert!(html.contains("<table><thead><tr><th>A</th><th>B</th></tr></thead>"));
        assert!(html.contains("<svg"));
        assert!(html.contains("<span class=\"tok-kw\">let</span>"));
        assert!(html.contains("</code></pre>"));
    }

    #[test]
    fn inline_images_and_list_starts_match_preview() {
        let md = "text ![cat](img.png) **end**\n\n3. first\n4. next\n\n12) last\n";
        let html = export_markdown_to_html("Title", &crop::Rope::from(md), false);
        assert!(
            html.contains("<p>text <img src=\"img.png\" alt=\"cat\"/> <strong>end</strong></p>")
        );
        assert!(html.contains("<ol start=\"3\">\n<li>first</li>\n<li>next</li>"));
        assert!(html.contains("<ol start=\"12\">"));
        assert!(!render_inline_html("text ![bad](javascript:bad) end", 0).contains("<img"));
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
