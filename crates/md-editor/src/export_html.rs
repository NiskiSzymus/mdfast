use crate::latex::render_math_svg;
use crate::live_preview::{
    BlockGroupKind, LineKind, LiveBlockIndex, LiveStyleRole, classify_line, project_inline_line,
};
use crate::mermaid::render_mermaid_svg;

/// Exports a Markdown document to a standalone HTML5 page with inline CSS,
/// GFM tables, task lists, embedded Mermaid SVGs, and display LaTeX SVGs.
pub fn export_markdown_to_html(title: &str, rope: &crop::Rope, is_dark: bool) -> String {
    let index = LiveBlockIndex::build(rope, 0);
    let total = rope.line_len();
    let mut body = String::with_capacity(rope.byte_len().saturating_mul(2));
    let mut line_idx = 0usize;
    let mut in_ul = false;
    let mut buf = String::new();

    let close_ul = |out: &mut String, flag: &mut bool| {
        if *flag {
            out.push_str("</ul>\n");
            *flag = false;
        }
    };

    while line_idx < total {
        buf.clear();
        for chunk in rope.line(line_idx).chunks() {
            buf.push_str(chunk);
        }

        let kind = classify_line(line_idx, &buf, &index);
        match kind {
            LineKind::Heading {
                level,
                content_start,
            } => {
                close_ul(&mut body, &mut in_ul);
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!("<h{level}>{inner}</h{level}>\n"));
                line_idx += 1;
            }
            LineKind::HorizontalRule => {
                close_ul(&mut body, &mut in_ul);
                body.push_str("<hr/>\n");
                line_idx += 1;
            }
            LineKind::Blockquote { content_start, .. } => {
                close_ul(&mut body, &mut in_ul);
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!("<blockquote>{inner}</blockquote>\n"));
                line_idx += 1;
            }
            LineKind::BulletList { content_start, .. } => {
                if !in_ul {
                    body.push_str("<ul>\n");
                    in_ul = true;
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
                if !in_ul {
                    body.push_str("<ul class=\"tasks\">\n");
                    in_ul = true;
                }
                let attr = if checked { " checked" } else { "" };
                let inner = render_inline_html(&buf, content_start);
                body.push_str(&format!(
                    "<li><input type=\"checkbox\" disabled{attr}/> {inner}</li>\n"
                ));
                line_idx += 1;
            }
            LineKind::CodeOpen { language } => {
                close_ul(&mut body, &mut in_ul);
                let cls = language
                    .as_deref()
                    .map(|l| format!(" class=\"language-{}\"", escape_html(l)))
                    .unwrap_or_default();
                body.push_str(&format!("<pre><code{cls}>"));
                line_idx += 1;
            }
            LineKind::CodeClose => {
                body.push_str("</code></pre>\n");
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
                    close_ul(&mut body, &mut in_ul);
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
                    close_ul(&mut body, &mut in_ul);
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
                close_ul(&mut body, &mut in_ul);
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
                close_ul(&mut body, &mut in_ul);
                if buf.trim().is_empty() {
                    body.push('\n');
                } else {
                    let inner = render_inline_html(&buf, 0);
                    body.push_str(&format!("<p>{inner}</p>\n"));
                }
                line_idx += 1;
            }
        }
    }
    close_ul(&mut body, &mut in_ul);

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
  .diagram, .math {{ margin: 1rem 0; overflow-x: auto; }}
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

fn render_inline_html(raw: &str, content_start: usize) -> String {
    let map = project_inline_line(raw, content_start);
    let text = &map.display_text;
    if map.spans.is_empty() {
        return escape_html(text);
    }

    let mut out = String::with_capacity(text.len() + 32);
    let mut cursor = 0usize;
    let mut spans = map.spans;
    spans.sort_by_key(|s| s.range.start);

    for span in spans {
        if span.range.start < cursor || span.range.start >= span.range.end {
            continue;
        }
        out.push_str(&escape_html(&text[cursor..span.range.start]));
        let chunk = escape_html(&text[span.range.start..span.range.end]);
        let wrapped = match span.role {
            LiveStyleRole::Code => format!("<code>{chunk}</code>"),
            LiveStyleRole::Link => format!("<span class=\"link\">{chunk}</span>"),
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
    let max = rope.line_len().saturating_sub(1);
    for idx in start..=end.min(max) {
        for chunk in rope.line(idx).chunks() {
            out.push_str(chunk);
        }
        out.push('\n');
    }
    out
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_headings_tables_and_diagrams_to_html() {
        let md = "# Title\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n```mermaid\nflowchart LR\n  A --> B\n```\n";
        let rope = crop::Rope::from(md);
        let html = export_markdown_to_html("Test", &rope, true);
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<table><thead><tr><th>A</th><th>B</th></tr></thead>"));
        assert!(html.contains("<svg"));
    }
}
