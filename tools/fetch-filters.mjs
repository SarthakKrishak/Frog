// Refreshes the filter snapshot that ships inside the exe, so blocking works on
// the very first page load. Frog updates the lists itself after that.
// Usage: node tools/fetch-filters.mjs
import { writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { gzipSync } from 'node:zlib';

const out = resolve(import.meta.dirname, '../assets/filters');
const lists = {
  easylist: 'https://easylist.to/easylist/easylist.txt',
  easyprivacy: 'https://easylist.to/easylist/easyprivacy.txt',
};
await Promise.all(Object.entries(lists).map(async ([name, url]) => {
  const res = await fetch(url, { signal: AbortSignal.timeout(40000) });
  const text = await res.text();
  if (!res.ok || !text.startsWith('[Adblock')) throw new Error(`${name}: unexpected response (${res.status})`);
  const gz = gzipSync(text, { level: 9 });
  writeFileSync(join(out, `${name}.txt.gz`), gz);
  console.log(`${name}: ${text.split('\n').length} lines, ${(gz.length / 1024).toFixed(0)} KB compressed`);
}));
