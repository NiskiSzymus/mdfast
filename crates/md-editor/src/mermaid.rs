use std::collections::HashMap;

use crate::escape_xml;

/// Renders core Mermaid diagram types (`flowchart`/`graph`, `sequenceDiagram`,
/// `stateDiagram`/`stateDiagram-v2`) directly to pure SVG without WebView.
///
/// Returns `None` for unsupported diagram types so the editor can fall back cleanly
/// to a syntax-highlighted fenced code block.
pub fn render_mermaid_svg(source: &str, is_dark: bool) -> Option<String> {
    let first_line = source
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))?;

    if first_line.starts_with("flowchart") || first_line.starts_with("graph") {
        let horizontal = first_line.contains("LR") || first_line.contains("RL");
        render_flowchart(source, horizontal, is_dark)
    } else if first_line.starts_with("sequenceDiagram") {
        render_sequence(source, is_dark)
    } else if first_line.starts_with("stateDiagram") {
        render_state_diagram(source, is_dark)
    } else {
        None
    }
}

struct Palette {
    bg: &'static str,
    border: &'static str,
    node_fill: &'static str,
    node_stroke: &'static str,
    fg: &'static str,
    fg_muted: &'static str,
    edge: &'static str,
}

fn palette(is_dark: bool) -> Palette {
    if is_dark {
        Palette {
            bg: "#16191e",
            border: "#2d333b",
            node_fill: "#21262d",
            node_stroke: "#58a6ff",
            fg: "#e6edf3",
            fg_muted: "#8b949e",
            edge: "#79c0ff",
        }
    } else {
        Palette {
            bg: "#f6f8fa",
            border: "#d8dde4",
            node_fill: "#ffffff",
            node_stroke: "#0969da",
            fg: "#1f2328",
            fg_muted: "#59636e",
            edge: "#0969da",
        }
    }
}

#[derive(Clone, Copy)]
enum NodeShape {
    Rect,
    Round,
    Diamond,
}

struct FlowNode {
    label: String,
    shape: NodeShape,
    layer: usize,
    order_in_layer: usize,
}

struct FlowEdge {
    from: usize,
    to: usize,
    label: Option<String>,
    dashed: bool,
}

fn render_flowchart(source: &str, horizontal: bool, is_dark: bool) -> Option<String> {
    let p = palette(is_dark);
    let mut nodes: Vec<FlowNode> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<FlowEdge> = Vec::new();

    for raw in source.lines().skip(1) {
        let line = raw.trim().trim_end_matches(';');
        if line.is_empty()
            || line.starts_with("%%")
            || line.starts_with("subgraph")
            || line == "end"
            || line.starts_with("classDef")
            || line.starts_with("style ")
        {
            continue;
        }

        let chain = split_flow_edges(line);
        if !chain.is_empty() {
            for (lhs, rhs, label, dashed) in chain {
                let from_idx = upsert_node(&mut nodes, &mut ids, lhs);
                let to_idx = upsert_node(&mut nodes, &mut ids, rhs);
                edges.push(FlowEdge {
                    from: from_idx,
                    to: to_idx,
                    label,
                    dashed,
                });
            }
        } else if !line.contains(' ')
            || line.contains('[')
            || line.contains('(')
            || line.contains('{')
        {
            let _ = upsert_node(&mut nodes, &mut ids, line);
        }
    }

    if nodes.is_empty() {
        return None;
    }

    // Simple longest-path layering (bounded iterations to stay safe on cycles).
    for _ in 0..nodes.len().min(16) {
        let mut changed = false;
        for edge in &edges {
            if edge.from != edge.to && nodes[edge.to].layer <= nodes[edge.from].layer {
                nodes[edge.to].layer = nodes[edge.from].layer + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let max_layer = nodes.iter().map(|n| n.layer).max().unwrap_or(0);
    let mut layer_counts = vec![0usize; max_layer + 1];
    for node in &mut nodes {
        node.order_in_layer = layer_counts[node.layer];
        layer_counts[node.layer] += 1;
    }
    let max_per_layer = layer_counts.into_iter().max().unwrap_or(1);

    let box_w = 136.0f32;
    let box_h = 44.0f32;
    let gap_main = 64.0f32;
    let gap_cross = 36.0f32;
    let pad = 28.0f32;

    let (svg_w, svg_h) = if horizontal {
        (
            pad * 2.0 + (max_layer + 1) as f32 * box_w + max_layer as f32 * gap_main,
            pad * 2.0
                + max_per_layer as f32 * box_h
                + (max_per_layer.saturating_sub(1)) as f32 * gap_cross,
        )
    } else {
        (
            pad * 2.0
                + max_per_layer as f32 * box_w
                + (max_per_layer.saturating_sub(1)) as f32 * gap_cross,
            pad * 2.0 + (max_layer + 1) as f32 * box_h + max_layer as f32 * gap_main,
        )
    };

    let centers: Vec<(f32, f32)> = nodes
        .iter()
        .map(|n| {
            if horizontal {
                (
                    pad + n.layer as f32 * (box_w + gap_main) + box_w * 0.5,
                    pad + n.order_in_layer as f32 * (box_h + gap_cross) + box_h * 0.5,
                )
            } else {
                (
                    pad + n.order_in_layer as f32 * (box_w + gap_cross) + box_w * 0.5,
                    pad + n.layer as f32 * (box_h + gap_main) + box_h * 0.5,
                )
            }
        })
        .collect();

    let mut body = String::new();
    let font = if cfg!(windows) {
        "Segoe UI, Consolas, sans-serif"
    } else {
        "sans-serif"
    };

    // Edges
    for edge in &edges {
        let (x1, y1) = centers[edge.from];
        let (x2, y2) = centers[edge.to];
        let (sx, sy, ex, ey) = if horizontal {
            (x1 + box_w * 0.5, y1, x2 - box_w * 0.5, y2)
        } else {
            (x1, y1 + box_h * 0.5, x2, y2 - box_h * 0.5)
        };
        let dash = if edge.dashed {
            r#" stroke-dasharray="5,4""#
        } else {
            ""
        };
        body.push_str(&format!(
            r#"<line x1="{sx:.1}" y1="{sy:.1}" x2="{ex:.1}" y2="{ey:.1}" stroke="{}" stroke-width="1.6"{dash} marker-end="url(#arrow)"/>"#,
            p.edge
        ));
        if let Some(lbl) = &edge.label {
            let mx = (sx + ex) * 0.5;
            let my = (sy + ey) * 0.5 - 6.0;
            body.push_str(&format!(
                r#"<text x="{mx:.1}" y="{my:.1}" text-anchor="middle" font-family="{font}" font-size="11" fill="{}">{}</text>"#,
                p.fg_muted,
                escape_xml(lbl),
            ));
        }
    }

    // Nodes
    for (idx, node) in nodes.iter().enumerate() {
        let (cx, cy) = centers[idx];
        let x = cx - box_w * 0.5;
        let y = cy - box_h * 0.5;
        match node.shape {
            NodeShape::Diamond => {
                body.push_str(&format!(
                    r#"<polygon points="{cx:.1},{y:.1} {:.1},{cy:.1} {cx:.1},{:.1} {x:.1},{cy:.1}" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
                    x + box_w,
                    y + box_h,
                    p.node_fill,
                    p.node_stroke,
                ));
            }
            NodeShape::Round => {
                body.push_str(&format!(
                    r#"<rect x="{x:.1}" y="{y:.1}" width="{box_w:.1}" height="{box_h:.1}" rx="20" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
                    p.node_fill, p.node_stroke,
                ));
            }
            NodeShape::Rect => {
                body.push_str(&format!(
                    r#"<rect x="{x:.1}" y="{y:.1}" width="{box_w:.1}" height="{box_h:.1}" rx="6" fill="{}" stroke="{}" stroke-width="1.5"/>"#,
                    p.node_fill, p.node_stroke,
                ));
            }
        }
        let label = truncate_label(&node.label, 18);
        body.push_str(&format!(
            r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="{font}" font-size="12.5" fill="{}">{}</text>"#,
            cy + 4.5,
            p.fg,
            escape_xml(&label),
        ));
    }

    Some(wrap_svg(svg_w, svg_h, &p, &body))
}

fn split_flow_edges(line: &str) -> Vec<(&str, &str, Option<String>, bool)> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some((pos, op, dashed)) = find_earliest_flow_op(rest) {
        let lhs = rest[..pos].trim();
        let mut after = rest[pos + op.len()..].trim();
        let mut label = None;
        if let Some(after_pipe) = after.strip_prefix('|')
            && let Some(end_pipe) = after_pipe.find('|')
        {
            label = Some(after_pipe[..end_pipe].trim().to_owned());
            after = after_pipe[end_pipe + 1..].trim();
        }
        if let Some((next_pos, _, _)) = find_earliest_flow_op(after) {
            let rhs = after[..next_pos].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                out.push((lhs, rhs, label, dashed));
            }
            // Keep `rhs` as the left-hand side of the next chained arrow.
            rest = after;
        } else {
            if !lhs.is_empty() && !after.is_empty() {
                out.push((lhs, after, label, dashed));
            }
            break;
        }
    }
    out
}

fn find_earliest_flow_op(s: &str) -> Option<(usize, &'static str, bool)> {
    let mut best: Option<(usize, &'static str, bool)> = None;
    for (op, dashed) in [
        ("-.->", true),
        ("==>", false),
        ("-->", false),
        ("->", false),
    ] {
        if let Some(pos) = s.find(op)
            && best.is_none_or(|(bp, _, _)| pos < bp)
        {
            best = Some((pos, op, dashed));
        }
    }
    best
}

fn upsert_node(nodes: &mut Vec<FlowNode>, ids: &mut HashMap<String, usize>, token: &str) -> usize {
    let (id, label, shape) = parse_node_token(token);
    if let Some(&idx) = ids.get(&id) {
        if label != id {
            nodes[idx].label = label;
            nodes[idx].shape = shape;
        }
        idx
    } else {
        let idx = nodes.len();
        ids.insert(id.clone(), idx);
        nodes.push(FlowNode {
            label,
            shape,
            layer: 0,
            order_in_layer: 0,
        });
        idx
    }
}

fn parse_node_token(raw: &str) -> (String, String, NodeShape) {
    let s = raw.trim();
    if let Some(open) = s.find('[')
        && let Some(close) = s.rfind(']')
        && close > open
    {
        let id = s[..open].trim().to_owned();
        let lbl = s[open + 1..close].trim().trim_matches('"').to_owned();
        return (id, lbl, NodeShape::Rect);
    }
    if let Some(open) = s.find('{')
        && let Some(close) = s.rfind('}')
        && close > open
    {
        let id = s[..open].trim().to_owned();
        let lbl = s[open + 1..close].trim().trim_matches('"').to_owned();
        return (id, lbl, NodeShape::Diamond);
    }
    if let Some(open) = s.find('(')
        && let Some(close) = s.rfind(')')
        && close > open
    {
        let id = s[..open].trim().to_owned();
        let lbl = s[open + 1..close]
            .trim_matches(|c| c == '(' || c == ')' || c == '"' || c == ' ')
            .to_owned();
        return (id, lbl, NodeShape::Round);
    }
    (s.to_owned(), s.to_owned(), NodeShape::Rect)
}

fn render_sequence(source: &str, is_dark: bool) -> Option<String> {
    let p = palette(is_dark);
    let mut participants: Vec<String> = Vec::new();
    let mut p_idx: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<(usize, usize, String, bool)> = Vec::new();

    for raw in source.lines().skip(1) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("participant ") {
            let name = rest.split(" as ").next().unwrap_or(rest).trim();
            if !name.is_empty() && !p_idx.contains_key(name) {
                p_idx.insert(name.to_owned(), participants.len());
                participants.push(name.to_owned());
            }
            continue;
        }
        for (op, dashed) in [("-->>", true), ("->>", false), ("-->", true), ("->", false)] {
            if let Some(pos) = line.find(op) {
                let from = line[..pos].trim();
                let rhs = line[pos + op.len()..].trim();
                let (to, msg) = rhs
                    .split_once(':')
                    .map(|(t, m)| (t.trim(), m.trim()))
                    .unwrap_or((rhs, ""));
                if from.is_empty() || to.is_empty() {
                    break;
                }
                let fi = *p_idx.entry(from.to_owned()).or_insert_with(|| {
                    participants.push(from.to_owned());
                    participants.len() - 1
                });
                let ti = *p_idx.entry(to.to_owned()).or_insert_with(|| {
                    participants.push(to.to_owned());
                    participants.len() - 1
                });
                messages.push((fi, ti, msg.to_owned(), dashed));
                break;
            }
        }
    }

    if participants.is_empty() {
        return None;
    }

    let col_w = 150.0f32;
    let pad = 28.0f32;
    let header_h = 36.0f32;
    let msg_h = 38.0f32;
    let svg_w = pad * 2.0 + participants.len() as f32 * col_w;
    let svg_h = pad * 2.0 + header_h + 24.0 + messages.len().max(1) as f32 * msg_h;
    let font = if cfg!(windows) {
        "Segoe UI, Consolas, sans-serif"
    } else {
        "sans-serif"
    };

    let mut body = String::new();
    for (i, name) in participants.iter().enumerate() {
        let cx = pad + i as f32 * col_w + col_w * 0.5;
        let x = cx - 54.0;
        body.push_str(&format!(
            r#"<rect x="{x:.1}" y="{pad:.1}" width="108" height="{header_h:.1}" rx="6" fill="{}" stroke="{}" stroke-width="1.4"/>"#,
            p.node_fill, p.node_stroke,
        ));
        body.push_str(&format!(
            r#"<text x="{cx:.1}" y="{:.1}" text-anchor="middle" font-family="{font}" font-size="12.5" fill="{}">{}</text>"#,
            pad + 22.0,
            p.fg,
            escape_xml(&truncate_label(name, 14)),
        ));
        body.push_str(&format!(
            r#"<line x1="{cx:.1}" y1="{:.1}" x2="{cx:.1}" y2="{:.1}" stroke="{}" stroke-width="1" stroke-dasharray="4,4"/>"#,
            pad + header_h,
            svg_h - pad,
            p.fg_muted,
        ));
    }

    for (mi, (from, to, msg, dashed)) in messages.iter().enumerate() {
        let y = pad + header_h + 28.0 + mi as f32 * msg_h;
        let x1 = pad + *from as f32 * col_w + col_w * 0.5;
        let x2 = pad + *to as f32 * col_w + col_w * 0.5;
        let dash = if *dashed {
            r#" stroke-dasharray="5,4""#
        } else {
            ""
        };
        body.push_str(&format!(
            r#"<line x1="{x1:.1}" y1="{y:.1}" x2="{x2:.1}" y2="{y:.1}" stroke="{}" stroke-width="1.5"{dash} marker-end="url(#arrow)"/>"#,
            p.edge,
        ));
        if !msg.is_empty() {
            let mx = (x1 + x2) * 0.5;
            body.push_str(&format!(
                r#"<text x="{mx:.1}" y="{:.1}" text-anchor="middle" font-family="{font}" font-size="11.5" fill="{}">{}</text>"#,
                y - 6.0,
                p.fg,
                escape_xml(&truncate_label(msg, 28)),
            ));
        }
    }

    Some(wrap_svg(svg_w, svg_h, &p, &body))
}

fn render_state_diagram(source: &str, is_dark: bool) -> Option<String> {
    let mut normalized = String::from("flowchart LR\n");
    for raw in source.lines().skip(1) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if let Some((lhs, rhs)) = line.split_once("-->") {
            let from = lhs.trim().replace("[*]", "START((●))");
            let (to_raw, label) = rhs
                .split_once(':')
                .map(|(t, l)| (t.trim(), Some(l.trim())))
                .unwrap_or((rhs.trim(), None));
            let to = to_raw.replace("[*]", "END((◉))");
            if let Some(lbl) = label {
                normalized.push_str(&format!("{from} -->|{lbl}| {to}\n"));
            } else {
                normalized.push_str(&format!("{from} --> {to}\n"));
            }
        }
    }
    render_flowchart(&normalized, true, is_dark)
}

fn wrap_svg(w: f32, h: f32, p: &Palette, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}">
<defs>
  <marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
    <path d="M 0 1 L 10 5 L 0 9 z" fill="{edge}"/>
  </marker>
</defs>
<rect x="0.5" y="0.5" width="{bw:.1}" height="{bh:.1}" rx="6" fill="{bg}" stroke="{border}" stroke-width="1"/>
{body}
</svg>"#,
        edge = p.edge,
        bw = w - 1.0,
        bh = h - 1.0,
        bg = p.bg,
        border = p.border,
    )
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_flowchart_sequence_and_state() {
        let fc = "flowchart LR\n  A[Start] -->|go| B{Check}\n  B --> C((Done))\n";
        let svg = render_mermaid_svg(fc, true).expect("flowchart svg");
        assert!(svg.contains("Start") && svg.contains("polygon") && svg.contains("marker-end"));

        let seq = "sequenceDiagram\n  User->>App: Open\n  App-->>User: Frame 1\n";
        let seq_svg = render_mermaid_svg(seq, false).expect("sequence svg");
        assert!(seq_svg.contains("User") && seq_svg.contains("Open"));

        let st = "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Editing: type\n";
        let st_svg = render_mermaid_svg(st, true).expect("state svg");
        assert!(st_svg.contains("Idle") && st_svg.contains("Editing"));
    }

    #[test]
    fn returns_none_for_unsupported_diagram() {
        assert!(render_mermaid_svg("gantt\n  title Plan\n", true).is_none());
    }

    #[test]
    fn splits_chained_flowchart_edges() {
        let fc = "flowchart LR\n  A --> B -->|step| C\n";
        let svg = render_mermaid_svg(fc, false).expect("chained flowchart");
        assert_eq!(svg.matches("<line ").count(), 2);
        assert!(svg.contains(">B<"));
        assert!(!svg.contains("B --&gt;"));
    }
}
