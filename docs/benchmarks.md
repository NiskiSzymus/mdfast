# Release benchmarks

Open the [latest stable release](https://github.com/NiskiSzymus/mdfast/releases/latest) and download **benchmarks.html** to explore the results offline. Choose a platform, document size, metric, percentile and two versions. The chart follows the history included in that release. Earlier releases without reports are covered separately [below](#historical-core-measurements).

| File | Contents |
| --- | --- |
| `benchmarks.html` | Self-contained charts and a comparison table |
| `benchmarks.md` | Environment, versions and all measurements |
| `benchmarks.csv` | One row per metric, platform and applicable size, with relative changes |
| `benchmarks.json` | Raw samples in nanoseconds, binary sizes in bytes, metadata and previous summaries |

## What the numbers mean

Each platform runs the same two Rust examples in release mode. The [fixture generator](../crates/md-core/examples/common/mod.rs) produces UTF-8 Markdown with CRLF line endings, headings, styled paragraphs, links and fenced Rust blocks. The suite covers 1,000, 10,000, 50,000, 100,000 and 500,000 lines. The README uses 50,000 lines (3,445,501 bytes).

| Metric | Timed operation |
| --- | --- |
| `load` | Decode bytes already in memory and construct a document |
| `disk_open`, `disk_save` | Read a freshly written file, then save it atomically at the same path. File system caches can be warm. |
| `prefix_parse`, `block_parse` | Parse the first 64 KiB or the whole rope with the block grammar |
| `flat_parse`, `flat_update` | Parse a contiguous buffer or copy, edit and reparse it |
| `extract_features` | Extract document features from the block tree |
| `rope_edit`, `block_update` | Insert one character near the middle, then update the block tree, timed separately |
| `inline_line`, `inline_viewport` | Parse inline content for a line or an approximately 70-line region |
| `undo_parse`, `snapshot` | Undo and reparse, or clone the rope snapshot |
| `typing`, `enter` | Insert text or a newline, count words and prepare an editor canvas |
| `typing_outline`, `typing_find`, `typing_outline_find` | Type with up to 64 outline entries collected, a no-match search active, or both |
| `literal_search`, `regex_search` | Set a matching literal or regular expression and select the first hit |
| `html_export` | Generate a standalone HTML string in memory |
| `mdfast`, `mdfast-mcp` | Uncompressed release executable sizes in MiB |

Typing includes synchronous editor work through canvas construction. It excludes GPUI layout, paint, display latency and background completion. The suite runs without a graphical session. It does not measure startup, FPS, RAM or CPU usage.

For each size and example the collector discards one warm-up process and runs five fresh processes. Each edit scenario contributes 31 consecutive operations per process, including the first edit. The report pools 155 samples and uses the observed value at zero-based index `round((n - 1) × p / 100)`. Single operations show the median of five measurements. Binary sizes are exact byte counts converted to MiB. Short operations may measure zero at the timer's resolution.

A negative change means less time or space. The denominator is the same metric, size and platform from the previous stable release in this commit's ancestry. A dash means no comparable value or a zero baseline. Runner hardware, operating systems, toolchains and load can change between runs. Treat changes as indications to investigate. The workflow has no performance thresholds. Bump `schema` in [metrics.mjs](../benchmarks/metrics.mjs) when changing workloads or statistics to start a new comparison history.

## Run locally

From the repository root, with [build prerequisites](../README.md#build-from-source) and Node.js 22 or later, run the following commands. No npm dependencies are required.

```sh
cargo build --release --locked -p md-app -p md-mcp
cargo build --release --locked -p md-core -p md-editor --example bench_50k --example bench_preview
node benchmarks/collect.mjs
node benchmarks/report.mjs local target/measurements target/report
```

Open `target/report/benchmarks.html`. To compare with an earlier report, append its `benchmarks.json` path to the final command and use a distinct name in place of `local`. Run on a quiet machine. The largest case can take several minutes.

For individual measurements, both examples accept `--lines` (1,000 to 500,000), `--edits` (1 to 10,000) and `--json`. Without options they print timings for 50,000 lines, with 500 edits in the core example and 31 per scenario in the preview example.

```sh
cargo run --release --locked -p md-core --example bench_50k -- --lines 50000 --edits 31 --json
cargo run --release --locked -p md-editor --example bench_preview -- --lines 10000
node --test benchmarks/report.test.mjs
cargo test --locked -p md-core --example bench_50k
```

## Publication

The [Release workflow](../.github/workflows/release.yml) runs on Windows x64, Linux x64 and macOS ARM64. A manual run on a branch produces a preview and downloadable Actions artifacts. Pushing a matching `v*` tag also creates a draft with a performance summary, reports and checksums. Missing or invalid measurements stop draft creation.

After publication, [Benchmark images](../.github/workflows/benchmark-images.yml) reads the latest stable release and updates four SVG files on the dedicated `benchmarks` branch. This requires repository contents write permission for GitHub Actions. The workflow initializes placeholders when it first lands on `main` and can be run manually after a change to the latest release. GitHub image caches may delay updates.

## Historical core measurements

These local measurements cover the release tags that predate automatic reporting. Each cell gives the median and the observed minimum–maximum in milliseconds. The wide ranges, including differences between identical core sources in v0.1.0 and v0.2.0, illustrate the impact of machine load.

| Core source | Load | Block parse | Extract features | Block update |
| --- | ---: | ---: | ---: | ---: |
| v0.1.0 | 2.35 (2.05–3.49) | 1090 (1010–2430) | 166 (158–264) | 91.1 (14.4–1850) |
| v0.2.0 | 2.46 (2.35–7.02) | 1230 (1160–2480) | 181 (161–268) | 69.2 (12.9–1960) |
| v0.3.0 | 2.19 (2.14–3.46) | 1080 (1060–2600) | 171 (163–331) | 78.4 (12.8–1740) |
| v0.4.0 | 3.11 (2.07–6.21) | 1160 (1000–2220) | 169 (152–325) | 72 (12.2–1750) |

Measured on Windows x64 (10.0.26300), Intel Core i5-11400F, Rust 1.100.1. Each build used the tag's `crates/md-core/src` with the same benchmark harness introduced here, the md-core manifest with its JSON dev dependency and dependency versions from `f4f1408`. Runs cycled through the four builds in tag order with one warm-up and five measured runs each at 50,000 lines and 31 edits. These are isolated core measurements. They are excluded from comparisons between GitHub-hosted release builds.
