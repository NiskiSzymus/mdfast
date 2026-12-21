use crate::escape_xml;

const MAX_LATEX_DEPTH: usize = 16;

/// Converts common LaTeX math commands into clean Unicode typography for inline Live Preview
/// and builds clean native SVGs (including real stacked fractions and radicals) for `$$...$$`
/// display math blocks.
pub fn latex_to_unicode(input: &str) -> String {
    latex_to_unicode_depth(input, 0)
}

fn latex_to_unicode_depth(input: &str, depth: usize) -> String {
    if depth >= MAX_LATEX_DEPTH {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        match chars[i] {
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                if !chars[i].is_ascii_alphabetic() {
                    let sym = match chars[i] {
                        ',' | ';' | ':' | ' ' => " ",
                        '{' => "{",
                        '}' => "}",
                        '\\' => "\n",
                        other => {
                            out.push(other);
                            ""
                        }
                    };
                    out.push_str(sym);
                    i += 1;
                    continue;
                }
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let cmd: String = chars[start..i].iter().collect();
                match cmd.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        skip_ws(&chars, &mut i);
                        let num = read_group(&chars, &mut i);
                        skip_ws(&chars, &mut i);
                        let den = read_group(&chars, &mut i);
                        out.push('(');
                        out.push_str(&latex_to_unicode_depth(&num, depth + 1));
                        out.push_str(")/(");
                        out.push_str(&latex_to_unicode_depth(&den, depth + 1));
                        out.push(')');
                    }
                    "sqrt" => {
                        skip_ws(&chars, &mut i);
                        let inner = read_group(&chars, &mut i);
                        out.push('√');
                        out.push('(');
                        out.push_str(&latex_to_unicode_depth(&inner, depth + 1));
                        out.push(')');
                    }
                    "text" | "mathrm" | "mathbf" | "mathit" | "operatorname" => {
                        skip_ws(&chars, &mut i);
                        out.push_str(&read_group(&chars, &mut i));
                    }
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" => {}
                    "quad" | "qquad" => out.push_str("  "),
                    other => {
                        if let Some(sym) = lookup_symbol(other) {
                            out.push_str(sym);
                        } else {
                            out.push('\\');
                            out.push_str(other);
                        }
                    }
                }
            }
            '^' => {
                i += 1;
                let grp = read_group(&chars, &mut i);
                for ch in grp.chars() {
                    out.push(to_superscript(ch).unwrap_or(ch));
                }
            }
            '_' => {
                i += 1;
                let grp = read_group(&chars, &mut i);
                for ch in grp.chars() {
                    out.push(to_subscript(ch).unwrap_or(ch));
                }
            }
            '{' | '}' => {
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Renders a `$$...$$` display math block to a crisp native SVG with real stacked `\frac` bars
/// and clean theme colors.
pub fn render_math_svg(expr: &str, is_dark: bool) -> String {
    let fg = if is_dark { "#e6edf3" } else { "#1f2328" };
    let bg = if is_dark { "#1c2026" } else { "#f6f8fa" };
    let border = if is_dark { "#30363d" } else { "#d8dde4" };
    let accent = if is_dark { "#f2cc60" } else { "#7d4e00" };

    let lines: Vec<&str> = expr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    let mut content_svg = String::new();
    let mut max_w = 180.0f32;
    let mut y = 26.0f32;
    let font_family = if cfg!(windows) {
        "Cambria Math, Consolas, sans-serif"
    } else {
        "serif"
    };

    for line in &lines {
        let (svg_part, w, h) = layout_math_line(line, 24.0, y, fg, accent, font_family);
        content_svg.push_str(&svg_part);
        max_w = max_w.max(w + 48.0);
        y += h + 14.0;
    }

    let height = (y + 10.0).max(58.0);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{max_w:.0}" height="{height:.0}" viewBox="0 0 {max_w:.0} {height:.0}">
<rect x="0.5" y="0.5" width="{bw:.1}" height="{bh:.1}" rx="6" fill="{bg}" stroke="{border}" stroke-width="1"/>
{content_svg}
</svg>"#,
        bw = max_w - 1.0,
        bh = height - 1.0,
    )
}

fn layout_math_line(
    line: &str,
    start_x: f32,
    base_y: f32,
    fg: &str,
    accent: &str,
    font: &str,
) -> (String, f32, f32) {
    let mut svg = String::new();
    let mut x = start_x;
    let mut row_height = 30.0f32;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut run = String::new();

    let flush = |run: &mut String, x: &mut f32, svg: &mut String| {
        if !run.is_empty() {
            let escaped = escape_xml(run);
            let w = run.chars().count() as f32 * 9.8;
            svg.push_str(&format!(
                r#"<text x="{:.1}" y="{:.1}" font-family="{font}" font-size="18" fill="{fg}">{escaped}</text>"#,
                *x,
                base_y + 12.0,
            ));
            *x += w;
            run.clear();
        }
    };

    while i < chars.len() {
        if let Some(cmd_len) = match_frac_cmd(&chars, i) {
            flush(&mut run, &mut x, &mut svg);
            i += cmd_len;
            skip_ws(&chars, &mut i);
            let num = latex_to_unicode(&read_group(&chars, &mut i));
            skip_ws(&chars, &mut i);
            let den = latex_to_unicode(&read_group(&chars, &mut i));
            let frac_w =
                (num.chars().count().max(den.chars().count()) as f32 * 9.5 + 14.0).max(28.0);
            let mid = x + frac_w * 0.5;
            svg.push_str(&format!(
                r#"<text x="{mid:.1}" y="{:.1}" text-anchor="middle" font-family="{font}" font-size="15" fill="{fg}">{}</text>"#,
                base_y - 2.0,
                escape_xml(&num),
            ));
            svg.push_str(&format!(
                r#"<line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}" stroke="{accent}" stroke-width="1.4"/>"#,
                x + 2.0,
                base_y + 5.0,
                x + frac_w - 2.0,
                base_y + 5.0,
            ));
            svg.push_str(&format!(
                r#"<text x="{mid:.1}" y="{:.1}" text-anchor="middle" font-family="{font}" font-size="15" fill="{fg}">{}</text>"#,
                base_y + 22.0,
                escape_xml(&den),
            ));
            x += frac_w + 6.0;
            row_height = row_height.max(46.0);
            continue;
        }
        // Accumulate chunk until next fraction command and convert with `latex_to_unicode`.
        let chunk_start = i;
        i += 1;
        while i < chars.len() && match_frac_cmd(&chars, i).is_none() {
            i += 1;
        }
        let slice: String = chars[chunk_start..i].iter().collect();
        run.push_str(&latex_to_unicode(&slice));
    }
    flush(&mut run, &mut x, &mut svg);

    (svg, x - start_x, row_height)
}

fn match_frac_cmd(chars: &[char], idx: usize) -> Option<usize> {
    for cmd in ["frac", "dfrac", "tfrac"] {
        if line_starts_with_cmd(chars, idx, cmd) {
            return Some(cmd.len() + 1);
        }
    }
    None
}

fn line_starts_with_cmd(chars: &[char], idx: usize, cmd: &str) -> bool {
    if chars.get(idx) != Some(&'\\') {
        return false;
    }
    let after = idx + 1;
    let cmd_chars: Vec<char> = cmd.chars().collect();
    if after + cmd_chars.len() > chars.len() {
        return false;
    }
    if chars[after..after + cmd_chars.len()] != cmd_chars[..] {
        return false;
    }
    chars
        .get(after + cmd_chars.len())
        .is_none_or(|c| !c.is_ascii_alphabetic())
}

fn skip_ws(chars: &[char], i: &mut usize) {
    while *i < chars.len() && chars[*i].is_whitespace() {
        *i += 1;
    }
}

fn read_group(chars: &[char], i: &mut usize) -> String {
    if *i >= chars.len() {
        return String::new();
    }
    if chars[*i] == '{' {
        *i += 1;
        let mut depth = 1usize;
        let start = *i;
        while *i < chars.len() && depth > 0 {
            if chars[*i] == '{' {
                depth += 1;
            } else if chars[*i] == '}' {
                depth -= 1;
                if depth == 0 {
                    let s: String = chars[start..*i].iter().collect();
                    *i += 1;
                    return s;
                }
            }
            *i += 1;
        }
        chars[start..*i].iter().collect()
    } else {
        let ch = chars[*i];
        *i += 1;
        ch.to_string()
    }
}

fn lookup_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "int" => "∫",
        "iint" => "∬",
        "oint" => "∮",
        "sum" => "∑",
        "prod" => "∏",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "cdot" => "·",
        "div" => "÷",
        "leq" | "le" => "≤",
        "geq" | "ge" => "≥",
        "neq" | "ne" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "propto" => "∝",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "neg" => "¬",
        "land" => "∧",
        "lor" => "∨",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        _ => return None,
    })
}

fn to_superscript(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'n' => 'ⁿ',
        'i' => 'ⁱ',
        _ => return None,
    })
}

fn to_subscript(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'i' => 'ᵢ',
        'n' => 'ₙ',
        'x' => 'ₓ',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_common_latex_expressions() {
        assert_eq!(latex_to_unicode("E = mc^2"), "E = mc²");
        assert_eq!(latex_to_unicode(r"\alpha + \beta \leq \infty"), "α + β ≤ ∞");
        assert_eq!(latex_to_unicode(r"\frac{a}{b}"), "(a)/(b)");
        assert_eq!(latex_to_unicode(r"\sqrt{x}"), "√(x)");
    }

    #[test]
    fn renders_valid_svg_for_display_math() {
        let svg = render_math_svg(r"\int_0^1 x^2 dx = \frac{1}{3}", true);
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("<line"));
        assert!(svg.ends_with("</svg>"));

        let dfrac_svg = render_math_svg(r"\dfrac{a}{b} + \tfrac{c}{d}", false);
        assert_eq!(dfrac_svg.matches("<line").count(), 2);
    }

    #[test]
    fn deep_nesting_caps_recursion_without_overflow() {
        let mut expr = "x".to_owned();
        for _ in 0..200 {
            expr = format!(r"\frac{{{expr}}}{{1}}");
        }
        let out = latex_to_unicode(&expr);
        assert!(!out.is_empty());
    }
}
