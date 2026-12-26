import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { Script } from 'node:vm';
import { change, platforms, sizes, summarize } from './metrics.mjs';

function run(id, time = 1000000) {
  const samples_ns = {};
  for (const name of ['load', 'prefix_parse', 'block_parse', 'flat_parse', 'flat_update',
    'inline_line', 'extract_features', 'undo_parse', 'snapshot', 'disk_open', 'disk_save',
    'literal_search', 'regex_search', 'html_export']) samples_ns[name] = Array(5).fill(time);
  for (const name of ['rope_edit', 'block_update', 'inline_viewport', 'typing', 'enter',
    'typing_find', 'typing_outline', 'typing_outline_find']) samples_ns[name] = Array(155).fill(time);
  return {
    id, commit: 'abc123', cpu: '</script>', binaries: { mdfast: 1048576, 'mdfast-mcp': 65536 },
    results: sizes.map(lines => ({ lines, bytes: lines * 70, samples_ns })),
  };
}

test('round to the nearest observed index in milliseconds without sorting the raw samples', () => {
  const input = run(platforms[0]);
  const times = input.results[0].samples_ns.typing;
  times.forEach((_, i) => { times[i] = (154 - i) * 1e6; });
  const rows = summarize([input]);
  const { p50, p95, p99 } = rows.find(row => row.name === 'typing');
  assert.deepEqual([p50, p95, p99], [77, 146, 152]);
  assert.equal(times[0], 154e6);
  assert.equal(rows.find(row => row.name === 'mdfast').p50, 1);
  assert.equal(change(1, 0), '—');
  assert.equal(change(1, 2), '-50.0%');
  assert.equal(change(2, 1), '+100.0%');
  times.pop();
  assert.throws(() => summarize([input]), /Invalid samples/);
});

test('first release, comparisons, offline chart, image placeholders and missing platforms', t => {
  const dir = mkdtempSync(join(tmpdir(), 'mdfast-report-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = name => readFileSync(join(dir, name), 'utf8');
  const invoke = (...args) => execFileSync(process.execPath, args, {
    env: { ...process.env, GITHUB_ACTIONS: 'true', GITHUB_SHA: 'abc123' }, stdio: 'pipe',
  });
  const images = (...args) => invoke('benchmarks/images.mjs', dir, ...args);
  const generate = (tag, ...args) => invoke('benchmarks/report.mjs', tag, dir, join(dir, tag), ...args);
  images();
  assert.match(file('performance.svg'), /Awaiting/);
  const write = (id, time) => writeFileSync(join(dir, id + '.json'), JSON.stringify(run(id, time)));
  write(platforms[0]);
  assert.throws(() => generate('v1'), /Expected all three/);
  platforms.forEach(id => write(id));
  generate('v1');
  assert.match(file('v1/summary.md'), /First comparable/);
  write(platforms[0], 1500000);
  generate('v2', join(dir, 'v1/benchmarks.json'));
  assert.match(file('v2/summary.md'), /1.5 ms \(\+50.0%\)/);
  assert.match(file('v2/benchmarks.csv'), /Windows-x64,50000,typing,ms,155,1.5,1.5,1.5,v1,\+50.0%/);
  const html = file('v2/benchmarks.html');
  assert.equal(html.match(/<\/script>/g).length, 1);
  assert.ok(!html.includes('/*DATA*/'));
  new Script(html.split('<script>')[1].split('</script>')[0]);
  assert.equal(JSON.parse(file('v2/benchmarks.json')).history.length, 1);
  images(join(dir, 'v2/benchmarks.json'));
  assert.match(file('performance.svg'), /\+50.0%/);
  assert.match(file('Windows-x64.svg'), /1.5 ms/);
  assert.match(file('Linux-x64.svg'), />1 ms</);
});
