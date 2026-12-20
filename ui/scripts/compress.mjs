import { readdirSync, readFileSync, writeFileSync, unlinkSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const distDir = fileURLToPath(new URL('../dist', import.meta.url));
let saved = 0;

function walk(dir) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) {
      walk(full);
    } else if (/\.(html|js|mjs|css|svg)$/i.test(name) && st.size > 256) {
      const raw = readFileSync(full);
      const gz = gzipSync(raw, { level: 9 });
      if (gz.length < raw.length) {
        writeFileSync(`${full}.gz`, gz);
        unlinkSync(full);
        saved += raw.length - gz.length;
      }
    }
  }
}

walk(distDir);
console.log(`Pre-gzipped UI assets — saved ${(saved / 1024).toFixed(1)} KiB inside embedded binary.`);
