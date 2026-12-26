// Run from the repository root after building the release binaries and examples.
import { execFileSync } from 'node:child_process';
import { mkdirSync, statSync, writeFileSync } from 'node:fs';
import { arch, cpus, platform, release } from 'node:os';
import { join } from 'node:path';

import { sizes } from './metrics.mjs';

const suffix = platform() === 'win32' ? '.exe' : '';
const system = { win32: 'Windows', darwin: 'macOS', linux: 'Linux' }[platform()];
const id = system + '-' + arch();
const root = join(process.env.CARGO_TARGET_DIR || 'target', 'release');
const output = process.argv[2] ?? 'target/measurements';
const run = (file, args) => execFileSync(file, args, { encoding: 'utf8' }).trim();
const results = [];

for (const lines of sizes) {
  console.log(`${id} | ${lines} lines`);
  const result = { lines, samples_ns: {} };
  for (const example of ['bench_50k', 'bench_preview']) {
    const binary = join(root, 'examples', example + suffix);
    for (let round = 0; round <= 5; round++) {
      const sample = JSON.parse(run(binary, ['--json', '--lines', String(lines), '--edits', '31']));
      result.bytes ??= sample.bytes;
      if (sample.lines !== lines || result.bytes !== sample.bytes) throw Error('Fixture mismatch');
      if (round === 0) continue; // Discard one warm-up process per example and size.
      for (const [name, values] of Object.entries(sample.samples_ns)) {
        (result.samples_ns[name] ??= []).push(...values);
      }
    }
  }
  results.push(result);
}

const report = {
  id, cpu: cpus()[0].model, os: release(), rust: run('rustc', ['-V']),
  commit: run('git', ['rev-parse', 'HEAD']), measured: new Date().toISOString(),
  binaries: Object.fromEntries(['mdfast', 'mdfast-mcp'].map(name =>
    [name, statSync(join(root, name + suffix)).size])),
  results,
};
mkdirSync(output, { recursive: true });
writeFileSync(join(output, id + '.json'), JSON.stringify(report) + '\n');
