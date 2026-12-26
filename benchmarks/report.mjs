import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { change, findMetric, format, highlights, platforms, schema, summarize } from './metrics.mjs';

const [tag, source, output, previous] = process.argv.slice(2);
if (!/^[\w.+-]+$/.test(tag) || !output) throw Error('Expected tag, input folder, output folder and optional previous JSON');
const read = path => JSON.parse(readFileSync(path, 'utf8'));
const runs = readdirSync(source).filter(f => f.endsWith('.json')).map(f => read(join(source, f)));
runs.sort((a, b) => platforms.indexOf(a.id) - platforms.indexOf(b.id));
const ids = runs.map(run => run.id);
if (!runs.length || new Set(ids).size !== runs.length || ids.some(id => !platforms.includes(id)) ||
    new Set(runs.map(run => run.commit)).size !== 1) throw Error('Inconsistent platform data');
if (process.env.GITHUB_ACTIONS && (ids.length !== platforms.length || runs[0].commit !== process.env.GITHUB_SHA)) {
  throw Error('Expected all three platforms from the same workflow commit');
}
const rows = summarize(runs);
const old = previous && read(previous);
if (old?.schema === schema) {
  for (const run of runs) {
    const prior = old.runs.find(r => r.id === run.id);
    if (prior && run.results.some(r => prior.results.find(f => f.lines === r.lines)?.bytes !== r.bytes)) {
      throw Error('Fixture changed without a benchmark schema update');
    }
  }
}
const environments = runs.map(({id, cpu, os, rust, commit, measured}) => ({id, cpu, os, rust, commit, measured}));
const history = old?.schema === schema && old.tag !== tag
  ? [...old.history, { tag: old.tag, rows: old.rows, environments: old.environments }] : [];
const base = history.at(-1);
const series = [...history, { tag, rows, environments }];
const key = r => [r.id, r.lines, r.name].join('/');
const baseline = new Map(base?.rows.map(row => [key(row), row]));
const files = {};
files['benchmarks.json'] = JSON.stringify({ schema, tag, runs, rows, environments, history });
files['benchmarks.csv'] = ['platform,lines,metric,unit,n,p50,p95,p99,baseline,p50_change,p95_change,p99_change',
  ...rows.map(row => {
    const prior = baseline.get(key(row));
    const deltas = ['p50','p95','p99'].map(p => prior?.[p] > 0 ? change(row[p], prior[p]) : '');
    return [row.id, row.lines || '', row.name, row.unit, row.n, row.p50, row.p95, row.p99,
      prior ? base.tag : '', ...deltas].join(',');
  })].join('\n');

const summary = [
  '## Performance', '',
  '50,000 lines. Typing includes synchronous view preparation and excludes layout and paint.',
  base ? `Changes vs ${base.tag}. Lower is better. Runner hardware may vary.` : 'First comparable measurements.',
  '', `| Metric | ${ids.join(' | ')} |`, `| --- |${' ---: |'.repeat(ids.length)}`,
];
for (const [name, label, p] of highlights) {
  const values = ids.map(id => {
    const value = findMetric(rows, id, name, p);
    const prior = findMetric(base?.rows ?? [], id, name, p);
    const delta = prior > 0 ? ` (${change(value, prior)})` : '';
    return format(value) + (name === 'mdfast' ? ' MiB' : ' ms') + delta;
  });
  summary.push(`| ${label} | ${values.join(' | ')} |`);
}
summary.push('', 'Download benchmarks.html for interactive charts or benchmarks.json for raw samples.');
files['summary.md'] = summary.join('\n');
const details = [`# mdfast ${tag}`, '', ...summary, '', '## Environments', ''];
for (const run of runs) details.push(`- ${run.id} (${run.os}), ${run.cpu}, ${run.rust}, ${run.measured}, ${run.commit}`);
details.push('', '## Measurements', '',
  '| Platform | Lines | Metric | Unit | Samples | p50 | p95 | p99 | p50 change |',
  '| --- | ---: | --- | --- | ---: | ---: | ---: | ---: | ---: |');
for (const r of rows) {
  details.push(`| ${r.id} | ${r.lines || '—'} | ${r.name} | ${r.unit} | ${r.n} | ${format(r.p50)} | ${format(r.p95)} | ${format(r.p99)} | ${change(r.p50, baseline.get(key(r))?.p50)} |`);
}
files['benchmarks.md'] = details.join('\n');
const html = readFileSync(new URL('./report.html', import.meta.url), 'utf8');
files['benchmarks.html'] = html.replace('/*DATA*/', () =>
  JSON.stringify({ series, ids }).replaceAll('<', '\\u003c'));
mkdirSync(output, { recursive: true });
for (const [name, content] of Object.entries(files)) writeFileSync(join(output, name), content + '\n');
