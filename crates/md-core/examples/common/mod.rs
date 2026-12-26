use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Default)]
pub struct Measurements {
    pub lines: usize,
    pub edits: usize,
    json: bool,
    samples: BTreeMap<String, Vec<u64>>,
}

impl Measurements {
    pub fn from_args(edits: usize) -> Self {
        let mut result = Self {
            lines: 50_000,
            edits,
            ..Self::default()
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--json" => result.json = true,
                "--edits" => {
                    result.edits = args
                        .next()
                        .expect("missing edit count")
                        .parse()
                        .expect("invalid edit count");
                    assert!((1..=10000).contains(&result.edits));
                }
                "--lines" => {
                    result.lines = args
                        .next()
                        .expect("missing line count")
                        .parse()
                        .expect("invalid line count");
                    assert!(
                        (1_000..=500_000).contains(&result.lines),
                        "expected 1000..=500000 lines"
                    );
                }
                _ => panic!("usage: [--json] [--lines N] [--edits N]"),
            }
        }
        result
    }

    pub fn record(&mut self, metric: &str, time: Duration) {
        self.samples
            .entry(metric.to_owned())
            .or_default()
            .push(time.as_nanos() as u64);
    }

    pub fn finish(self, bytes: usize) {
        if self.json {
            println!(
                "{}",
                serde_json::json!({
                    "lines": self.lines, "bytes": bytes, "samples_ns": self.samples
                })
            );
            return;
        }
        println!("mdfast | {} lines | {bytes} bytes", self.lines);
        for (metric, mut samples) in self.samples {
            let first = Duration::from_nanos(samples[0]);
            if samples.len() == 1 {
                println!("{metric:30} {first:?}");
                continue;
            }
            samples.sort_unstable();
            let pct = |p| Duration::from_nanos(samples[((samples.len() - 1) * p + 50) / 100]);
            println!(
                "{metric:30} first {first:?}  p50 {:?}  p95 {:?}  p99 {:?}  (n={})",
                pct(50usize),
                pct(95),
                pct(99),
                samples.len()
            );
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_preserves_requested_lines_and_crlf() {
        for lines in [1_000, 10_000, 50_000, 100_000, 500_000] {
            let fixture = build_fixture(lines);
            assert_eq!(fixture.lines().count(), lines);
            assert_eq!(fixture.matches("\r\n").count(), lines);
        }
    }
}
