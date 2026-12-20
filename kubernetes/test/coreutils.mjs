// The lab's runtime under Node: the JavaScript coreutils against the
// output the GNU ones give, the shell's pipes and redirects, the disk
// limits, and the three WASI programs (python, ruby, qjs) reading and
// writing the same disk.
// Usage: node test/coreutils.mjs [web]
import { readFileSync } from "node:fs";
import { makeTasks, makeHost, loadProgram } from "../web/host.js";
import { inlineNode } from "../web/kube/node.js";
import { Fs, LIMITS, putFile } from "../web/vfs.js";

const web = process.argv[2] ?? "web";
const compiled = {};
const bundles = (n) => (compiled[n] ??= loadProgram(n, (f) => readFileSync(`${web}/${f}`)));
const enc = new TextEncoder(), dec = new TextDecoder();
const sh = makeTasks(inlineNode("shell", bundles));

let bad = 0;
function report(ok, what, detail = "") {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}${ok ? "" : "\n" + String(detail).replace(/^/gm, "     ")}`);
  if (!ok) bad++;
}
const t0 = performance.now();
// A command line through the shell: [out, err, code].
const run = async (line) => { const r = await sh.run(line); return [r.out, r.err, r.code]; };
async function expect(line, out, what = line, code = 0) {
  const [o, e, c] = await run(line);
  report(o === out && c === code, what, `got ${JSON.stringify(o)} (code ${c}) ${e}\nwanted ${JSON.stringify(out)} (code ${code})`);
}

await expect("mkdir -p a/b/c", "");
await expect("echo hello world > a/f.txt", "");
await expect("cat a/f.txt", "hello world\n");
await expect("echo again >> a/f.txt", "");
await expect("cat -n a/f.txt", "     1\thello world\n     2\tagain\n");
await expect("ls a", "b\nf.txt\n");
await expect("ls -p a", "b/\nf.txt\n");
await expect("ls -R1p /a", "/a:\nb/\nf.txt\n\n/a/b:\nc/\n\n/a/b/c:\n", "ls -R1p (the format diskIo reads)");
await expect("ls nope", "", "ls of a missing path fails", 2);
await expect("printf '%s-%03d|%-4s|\\n' x 7 ab", "x-007|ab  |\n");
await expect("printf '%s\\n' a b c", "a\nb\nc\n", "printf reuses its format");
await expect("echo -n hi", "hi");
await expect("echo -e 'a\\tb'", "a\tb\n");
await expect("seq 3", "1\n2\n3\n");
await expect("seq 2 2 7", "2\n4\n6\n");
await expect("seq 5 | sort -r | head -n 2", "5\n4\n", "a pipe: seq | sort -r | head");
await expect("seq 10 | tail -n 3", "8\n9\n10\n");
await expect("seq 10 | tail -n +9", "9\n10\n");
await expect("printf 'b\\na\\nb\\nc\\n' | sort | uniq -c", "      1 a\n      2 b\n      1 c\n");
await expect("printf '10\\n9\\n100\\n' | sort -n", "9\n10\n100\n");
await expect("echo hello | tr a-z A-Z", "HELLO\n");
await expect("echo hello | tr -d l", "heo\n");
await expect("echo a:b:c | cut -d : -f 2,3", "b:c\n");
await expect("echo abcdef | cut -c 2-4", "bcd\n");
await expect("printf 'one two\\nthree\\n' | wc -l", "2\n");
await expect("printf 'one two\\nthree\\n' | wc", "      2       3      14\n");
await expect("wc -c a/f.txt", "18 a/f.txt\n");
await expect("echo hi | base64", "aGkK\n");
await expect("echo aGkK | base64 -d", "hi\n");
await expect("basename /x/y/z.py .py", "z\n");
await expect("dirname /x/y/z.py", "/x/y\n");
await expect("expr 2 + 3 '*' 4", "14\n");
await expect("factor 12", "12: 2 2 3\n");
await expect("uname -s", "Linux\n");
await expect("cp a/f.txt a/b/g.txt", "");
await expect("cp -r a/b a/d", "");
await expect("ls a/d", "c\ng.txt\n", "cp -r copies a directory");
await expect("mv a/d a/e", "");
await expect("ls a", "b\ne\nf.txt\n", "mv renames");
await expect("rm a/e", "", "rm of a directory without -r fails", 1);
await expect("rm -r a/e", "");
await expect("rmdir a/b", "", "rmdir of a non-empty directory fails", 1);
await expect("touch a/t", "");
await expect("ls a", "b\nf.txt\nt\n");
await expect("rg -n again a", "a/b/g.txt:2:again\na/f.txt:2:again\n", "rg searches a directory");
await expect("grep -c hello a/f.txt", "1\n");
await expect("grep -v hello a/f.txt", "again\n");
await expect("grep nothing a/f.txt", "", "grep with no match exits 1", 1);
await expect("echo x | tee a/tee.txt", "x\n");
await expect("cat a/tee.txt", "x\n");
await expect("cat < a/tee.txt", "x\n", "< reads a file");
await expect("nosuch", "", "an unknown command: 127", 127);
{
  const [, e] = await run("cat nope");
  report(/cat: nope: No such file or directory/.test(e), "errors name the file", e);
}

// The disk limits.
{
  let r = putFile(null, "big", new Uint8Array(LIMITS.fileBytes + 1));
  report(r.err !== 0, "a file over the per-file limit is refused", String(r.err));
  r = putFile(null, "no/such/dir/f", enc.encode("x"));
  report(r.err !== 0, "a file in a missing directory is refused", String(r.err));
  const fs = new Fs(putFile(null, "ok", enc.encode("x")).disk);
  report(dec.decode(fs.read("ok")) === "x", "a disk image round-trips");
}

// The interpreters, on the same disk as the coreutils.
await sh.put("hello.py", enc.encode("import sys, os\nprint('py', sys.version.split()[0], sorted(os.listdir('/a')))\nopen('/a/from-py.txt', 'w').write('written by python\\n')\n"));
let [o, e, c] = await run("python hello.py");
report(c === 0 && /^py 3\.12\.\d+ \['b', 'f\.txt', 't', 'tee\.txt'\]\n$/.test(o), "python runs a script and sees the disk", o + e);
[o, e, c] = await run("cat a/from-py.txt");
report(o === "written by python\n", "a file python wrote is on the disk for the next command", o + e);
[o, e, c] = await run("ruby --disable-gems -e 'puts RUBY_VERSION; puts File.read(\"/a/from-py.txt\")'");
report(c === 0 && /^3\.4\.\d+\nwritten by python\n$/.test(o), "ruby reads it", o + e);
[o, e, c] = await run("ruby --disable-gems -e 'require \"json\"; require \"set\"; puts JSON.generate(Set[2, 1].sort); File.write(\"/a/rb.txt\", \"x\")'");
report(c === 0 && o === "[1,2]\n", "ruby's standard library (json, set) is there", o + e);
[o, e, c] = await run("ls /");
report(o === "a\nhello.py\n", "the mounted library is not on the disk afterwards", o + e);
[o, e, c] = await run("qjs --std -e 'print(std.loadFile(\"/a/from-py.txt\").trim(), 6 * 7)'");
report(c === 0 && o === "written by python 42\n", "qjs reads it", o + e);
[o, e, c] = await run("echo 'some input' | python -c 'import sys; print(sys.stdin.read().upper(), end=\"\")'");
report(o === "SOME INPUT\n", "stdin reaches python through a pipe", o + e);
[o, e, c] = await run("python -c 'import sys; sys.exit(3)'");
report(c === 3, "python's exit code", String(c) + e);
{
  const host = makeHost(bundles);
  const t = performance.now();
  const r = await host.run(["python", "-c", "import time; time.sleep(0.2); print('slept')"], {});
  const ms = performance.now() - t;
  report(dec.decode(r.stdout) === "slept\n" && ms >= 190, `time.sleep waits (${ms.toFixed(0)} ms)`, dec.decode(r.stdout) + dec.decode(r.stderr));
  const r2 = await host.run(["python", "-c", "open('/x', 'wb').write(b'0' * (" + LIMITS.fileBytes + " + 1))"], {});
  report(r2.code !== 0 && /disk full/.test(dec.decode(r2.stderr)) && r2.disk === null, "a program that goes over the disk limits keeps no changes", dec.decode(r2.stderr));
}

console.log(`${((performance.now() - t0) / 1000).toFixed(1)} s`);
console.log(bad ? `${bad} FAILED` : "all passed");
process.exit(bad ? 1 : 0);
