// Render only fixed labels, a validated tag and numeric values from a published report.
import { readFileSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { change, findMetric, format, highlights, platforms, schema } from './metrics.mjs';

const [output, input] = process.argv.slice(2);
const report = input && JSON.parse(readFileSync(input, 'utf8'));
if (report && (report.schema !== schema || !/^v[\w.+-]+$/.test(report.tag))) throw Error('Unsupported report');
const base = report?.history.at(-1);
const title = report ? `mdfast ${report.tag} · 50,000 lines` : 'Awaiting the first benchmark release';
mkdirSync(output, { recursive: true });

function svg(name, width, height, contents) {
  const text = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">
<title>${title}</title>
<rect width="100%" height="100%" rx="6" fill="#152437"/>
<g font-family="DejaVu Sans, sans-serif" fill="#f3f7fc">
${contents}
</g></svg>\n`;
  writeFileSync(join(output, name + '.svg'), text);
}
function label(x, y, value, color = '#f3f7fc', size = 15) {
  return `<text x="${x}" y="${y}" fill="${color}" font-size="${size}">${value}</text>`;
}
const table = [label(20, 33, title, '#74ebce', 19)];
for (const [i, [, name]] of highlights.entries()) table.push(label(20, 105 + i * 36, name));
for (const [i, id] of platforms.entries()) {
  const x = 206 + i * 215;
  table.push(label(x, 68, id, '#aec4dc'));
  for (const [j, [name, , p]] of highlights.entries()) {
    const value = findMetric(report?.rows ?? [], id, name, p);
    if (report && !Number.isFinite(value)) throw Error(`Missing ${name} on ${id}`);
    const text = report ? format(value) + (name === 'mdfast' ? ' MiB' : ' ms') : '—';
    const y = 105 + j * 36;
    table.push(label(x, y, text));
    const prior = findMetric(base?.rows ?? [], id, name, p);
    if (prior > 0) table.push(label(x + 115, y, change(value, prior), '#aec4dc', 13));
    if (name === 'typing' && p === 95) {
      svg(id, 205, 24, label(8, 16, id + ' · p95', '#f3f7fc', 12) + label(125, 16, text, '#74ebce', 12));
    }
  }
}
table.push(label(20, 282, 'Lower is better. Changes compare with the previous measured release on the same platform.', '#aec4dc', 13));
svg('performance', 862, 302, table.join('\n'));
