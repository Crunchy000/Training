// The lab's small shell, over a command runner's `exec`: words with '…'
// and "…" quoting, pipes (a | b), and < > >> on files. Stages run one
// after another, each with the whole stdout of the last as its stdin.
const dec = new TextDecoder();

export function makeShell(exec, put) {
  function words(line) {
    const out = []; let cur = null, q = null;
    for (let i = 0; i < line.length; i++) {
      const c = line[i];
      if (q) { if (c === q) q = null; else cur += c; continue; }
      if (c === "'" || c === '"') { q = c; cur = cur ?? ""; continue; }
      if (c === " " || c === "\t") { if (cur !== null) out.push(cur); cur = null; continue; }
      if (c === "|" || c === "<" || c === ">") {
        if (cur !== null) out.push(cur); cur = null;
        if (c === ">" && line[i + 1] === ">") { out.push({ op: ">>" }); i++; } else out.push({ op: c });
        continue;
      }
      cur = (cur ?? "") + c;
    }
    if (q) throw new Error("unterminated quote");
    if (cur !== null) out.push(cur);
    return out;
  }

  // Run a command line; returns { out, err, code } (text for the terminal,
  // and the last stage's exit code).
  // `exec` and `put` may return promises (tasks in a worker).
  async function run(line) {
    let toks;
    try { toks = words(line); } catch (e) { return { out: "", err: `sh: ${e.message}\n`, code: 2 }; }
    if (!toks.length) return { out: "", err: "", code: 0 };
    const stages = [[]]; let redirect = null, input = null;
    for (let i = 0; i < toks.length; i++) {
      const t = toks[i];
      if (typeof t === "string") { stages[stages.length - 1].push(t); continue; }
      if (t.op === "|") { stages.push([]); continue; }
      const f = toks[++i];
      if (typeof f !== "string") return { out: "", err: `sh: missing file after ${t.op}\n`, code: 2 };
      if (t.op === "<") input = f; else redirect = { path: f, append: t.op === ">>" };
    }
    if (stages.some((s) => !s.length)) return { out: "", err: "sh: empty command in pipeline\n", code: 2 };
    let data = new Uint8Array(), err = "", code = 0;
    if (input) {
      const r = await exec(["cat", input]);
      if (r.code) return { out: "", err: dec.decode(r.stderr), code: 1 };
      data = r.stdout;
    }
    for (const argv of stages) {
      const r = await exec(argv, data);
      data = r.stdout; err += dec.decode(r.stderr); code = r.code;
    }
    if (redirect) {
      const e = await put(redirect.path, data, redirect.append);
      if (e) { err += `sh: ${redirect.path}: cannot write (error ${e})\n`; code = 1; }
      return { out: "", err, code };
    }
    return { out: dec.decode(data), err, code };
  }
  return { run };
}
