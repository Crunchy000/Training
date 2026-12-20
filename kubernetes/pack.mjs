// Pack a directory into a gzipped disk image (web/vfs.js's format), for a
// program's read-only library files (Ruby's standard library).
// Usage: node pack.mjs SRC_DIR OUT.img.gz [name-to-skip ...]
import { readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { writeDisk } from "./web/vfs.js";

const [src, out, ...skip] = process.argv.slice(2);
const entries = [];
(function walk(dir, pre) {
  for (const n of readdirSync(dir).sort()) {
    if (!pre && skip.includes(n)) continue;
    const p = join(dir, n), name = pre ? `${pre}/${n}` : n;
    if (statSync(p).isDirectory()) { entries.push({ name, dir: true, data: null }); walk(p, name); } else entries.push({ name, dir: false, data: readFileSync(p) });
  }
})(src, "");
const img = writeDisk(entries);
writeFileSync(out, gzipSync(img, { level: 9 }));
console.log(`${out}: ${entries.length} entries, ${img.length} bytes, ${statSync(out).size} gzipped`);
