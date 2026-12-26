export const schema = 1;
export const platforms = ['Windows-x64', 'Linux-x64', 'macOS-arm64'];
export const sizes = [1000, 10000, 50000, 100000, 500000];

const edits = ['rope_edit', 'block_update', 'inline_viewport', 'typing', 'enter',
  'typing_find', 'typing_outline', 'typing_outline_find'];
const singles = ['load', 'prefix_parse', 'block_parse', 'flat_parse', 'flat_update',
  'inline_line', 'extract_features', 'undo_parse', 'snapshot', 'disk_open', 'disk_save',
  'literal_search', 'regex_search', 'html_export'];

export const highlights = [
  ['load', 'Load into memory'],
  ['block_parse', 'Block parse'],
  ['typing', 'Typing p50'],
  ['typing', 'Typing p95', 95],
  ['mdfast', 'Editor size'],
];

export function summarize(runs) {
  const rows = [];
  for (const { id, binaries, results } of runs) {
    for (const name of ['mdfast', 'mdfast-mcp']) {
      if (!Number.isSafeInteger(binaries[name]) || binaries[name] <= 0) throw Error('Invalid binary size');
      rows.push({ id, lines: 0, name, unit: 'MiB', n: 1, p50: binaries[name] / 2 ** 20 });
    }
    for (const lines of sizes) {
      const fixture = results.find(item => item.lines === lines);
      if (!fixture || !(fixture.bytes > 0)) throw Error(`Missing ${lines}-line fixture`);
      for (const name of [...singles, ...edits]) {
        const times = fixture.samples_ns[name];
        const repeated = edits.includes(name);
        if (!Array.isArray(times) || times.length !== (repeated ? 155 : 5) ||
            times.some(t => !Number.isSafeInteger(t) || t < 0)) throw Error(`Invalid samples for ${name}`);
        const sorted = [...times].sort((a, b) => a - b);
        const pct = p => sorted[Math.round((times.length - 1) * p / 100)] / 1e6;
        const row = { id, lines, name, unit: 'ms', n: times.length, p50: pct(50) };
        if (repeated) Object.assign(row, { p95: pct(95), p99: pct(99) });
        rows.push(row);
      }
    }
  }
  return rows;
}

export function change(current, base) {
  if (!(base > 0)) return '—';
  const delta = 100 * (current / base - 1);
  return (delta > 0 ? '+' : '') + delta.toFixed(1) + '%';
}

export function findMetric(rows, id, name, p = 50) {
  return rows.find(row => row.id === id && row.name === name &&
    row.lines === (name === 'mdfast' ? 0 : 50000))?.['p' + p];
}

export function format(value) {
  return value == null ? '—' : Number(value.toPrecision(4)).toString();
}
