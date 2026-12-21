pub fn build_fixture(lines: usize) -> String {
    let mut out = String::with_capacity(lines * 56);
    let mut written = 0usize;
    let mut section = 0usize;

    while written < lines {
        section += 1;
        out.push_str(&format!("# Section {section}: Performance Benchmark\r\n"));
        written += 1;
        if written >= lines {
            break;
        }

        out.push_str("\r\n");
        written += 1;

        for p in 1..=8 {
            if written >= lines {
                break;
            }
            out.push_str(&format!(
                "Paragraph {p} with **bold**, *italic*, `code`, and [link](https://example.com/{section}).\r\n"
            ));
            written += 1;
        }

        if written + 5 <= lines && section.is_multiple_of(10) {
            out.push_str("```rust\r\nfn compute(x: usize) -> usize { x * 2 }\r\n```\r\n\r\n");
            written += 4;
        }
    }

    out
}

