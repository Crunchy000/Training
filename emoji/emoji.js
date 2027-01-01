// A wallpaper of emoji (or words) that are alive, on a <canvas>:
//
//   data-emoji     what is on it: "🍋 🌵 hello". A word stays whole, and
//                  emoji may be written with no space between them
//   data-pattern   mosaic, lotus, stacks, sprinkle, prism or pile
//   data-size      small, medium or large
//   data-spacing   close, roomy or wide: how far each is from the next
//   data-paint     "theme": in the colours of the theme; else in their own
//   data-animated  each emoji that Google has animated is that animation
//                  (one frame of it, while it is not playing); the page
//                  must have loaded lottie-canvas.js first
//
// The colours are the theme's: --bg, --deep and --light, where the canvas is.
// Each does something little now and then, gets out of the pointer's way, and
// jumps when it is tapped, and so do those around it. In a pile they fall,
// and can be picked up and thrown. Nothing is drawn under [data-clear], so
// that words over it can be read. For who asks for less motion it is still.
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
const TAU = Math.PI * 2;
const split = new Intl.Segmenter(undefined, { granularity: "grapheme" });
const things = (text) => {
  const out = [];
  for (const word of text.trim().split(/\s+/)) {
    if (!word) continue;
    if (/^[\p{L}\p{N}\p{P}]+$/u.test(word)) out.push(word.slice(0, 14));
    else for (const { segment } of split.segment(word)) out.push(segment);
  }
  return out.slice(0, 14);
};
const dice = (seed) => () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const rgb = (c) => { const x = document.createElement("canvas").getContext("2d"); x.fillStyle = c; x.fillRect(0, 0, 1, 1); return [...x.getImageData(0, 0, 1, 1).data]; };
// In the colours of the theme: the darkest of it `deep`, the lightest `light`.
const grey = (p, k) => p[k] * 0.3 + p[k + 1] * 0.59 + p[k + 2] * 0.11;
const range = (p) => { let lo = 255, hi = 0; for (let k = 0; k < p.length; k += 16) if (p[k + 3] > 200) { const g = grey(p, k); lo = Math.min(lo, g); hi = Math.max(hi, g); } return [lo, Math.max(40, hi - lo)]; };
const tint = (x, c, deep, light, [lo, wide]) => {
  const img = x.getImageData(0, 0, c.width, c.height), p = img.data;
  for (let k = 0; k < p.length; k += 4) {
    if (!p[k + 3]) continue;
    const g = Math.min(1, Math.max(0, (grey(p, k) - lo) / wide));
    for (let q = 0; q < 3; q++) p[k + q] = deep[q] + (light[q] - deep[q]) * g;
  }
  x.putImageData(img, 0, 0);
};

// Google's animated emoji: the file of one, fetched once.
const FILES = "https://fonts.gstatic.com/s/e/notoemoji/latest/";
const files = new Map();
const file = (text) => {
  if (!files.has(text)) files.set(text, (async () => {
    const bare = [...text].map((c) => c.codePointAt(0)).filter((n) => n !== 0xfe0f).map((n) => n.toString(16)).join("_");
    for (const name of [bare, bare + "_fe0f"]) {
      try { const r = await fetch(`${FILES}${name}/lottie.json`); if (r.ok) return await r.json(); } catch { return null; }
    }
    return null;
  })());
  return files.get(text);
};

const back = (u) => 1 + 2.7 * (u - 1) ** 3 + 1.7 * (u - 1) ** 2;
const ease = (u) => u * u * (3 - 2 * u);

// What one can do, from u = 0 to 1: [x, y, turn, wide, tall].
const TRICKS = {
  hop: (u) => { const j = Math.abs(Math.sin(u * TAU)) * (1 - u); return [0, -0.62 * j, 0, 1 - j * 0.1, 1 + j * 0.14]; },
  spin: (u) => [0, 0, ease(u) * TAU, 1, 1],
  wiggle: (u) => [0, 0, Math.sin(u * TAU * 3) * 0.34 * (1 - u), 1, 1],
  squash: (u) => { const s = Math.sin(u * TAU * 2) * (1 - u) * 0.34; return [0, s * 0.3, 0, 1 + s, 1 - s]; },
  pop: (u) => { const s = 1 + Math.sin(Math.min(1, back(u)) * Math.PI) * 0.42; return [0, 0, 0, s, s]; },
  look: (u) => [Math.sin(u * TAU) * 0.22, 0, Math.sin(u * TAU) * 0.16, 1, 1],
};
const NAMES = Object.keys(TRICKS);

class Wallpaper {
  constructor(canvas) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d");
    this.pointer = { x: -9e3, y: -9e3 };
    this.seen = false;
    this.lot = 0;
    const at = (e) => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    const over = canvas.parentElement;
    over.addEventListener("pointermove", (e) => {
      const [x, y] = at(e);
      if (this.held) { this.held.vx = (x - this.pointer.x) * 30; this.held.vy = (y - this.pointer.y) * 30; }
      if (e.pointerType === "mouse" || this.held) Object.assign(this.pointer, { x, y });
    });
    over.addEventListener("pointerleave", () => { if (!this.held) this.pointer.x = this.pointer.y = -9e3; });
    over.addEventListener("pointerdown", (e) => {
      if (e.target !== canvas) return;
      const [x, y] = at(e);
      if (this.pattern === "pile") {
        this.held = this.items.find((o) => Math.hypot(o.x - x, o.y - y) < o.r * 1.1) ?? null;
        if (this.held) { Object.assign(this.pointer, { x, y }); canvas.setPointerCapture(e.pointerId); return; }
      }
      this.jump(x, y);
    });
    for (const n of ["pointerup", "pointercancel"]) over.addEventListener(n, () => { this.held = null; });
    new ResizeObserver(() => this.lay()).observe(canvas);
    new IntersectionObserver(([e]) => { this.seen = e.isIntersecting; if (this.seen) go(); }).observe(canvas);
  }

  // Everything drawn once, each thing as a picture of its own.
  lay(fresh = false) {
    const { canvas, ctx } = this, d = canvas.dataset;
    const w = canvas.clientWidth, h = canvas.clientHeight, ratio = Math.min(devicePixelRatio, 2);
    if (!w || !h || (!fresh && w === this.w && h === this.h)) return;
    Object.assign(this, { w, h, pattern: d.pattern || "mosaic", drawn: false });
    canvas.width = w * ratio; canvas.height = h * ratio;
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    this.size = { small: 54, medium: 78, large: 116 }[d.size] ?? 78;
    this.size *= Math.min(1.35, Math.max(0.78, Math.sqrt(w * h) / 1080));
    this.gap = { close: 1, roomy: 1.3, wide: 1.7 }[d.spacing] ?? 1.3;
    const css = getComputedStyle(canvas), deep = rgb(css.getPropertyValue("--deep")), light = rgb(css.getPropertyValue("--light"));
    const themed = d.paint?.toLowerCase() === "theme", animated = "animated" in d && !!window.lottie;
    for (const p of this.pictures ?? []) p.anim?.destroy();
    const lot = ++this.lot;
    this.pictures = things(d.emoji || "🙂").map((text, i) => {
      let c = document.createElement("canvas"), x = c.getContext("2d", { willReadFrequently: true });
      const px = Math.round(this.size * 1.5 * ratio);
      const word = /^[\p{L}\p{N}\p{P}]+$/u.test(text);
      const font = word ? `${px * 0.72}px "Bagel Fat One", system-ui` : `${px * 0.78}px "Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", sans-serif`;
      x.font = font;
      const long = x.measureText(text).width;
      c.width = word ? Math.max(px, Math.ceil(long * 1.08)) : px * 2; c.height = word ? px : px * 2;
      x.font = font; x.textAlign = "center"; x.textBaseline = "alphabetic";
      const m = x.measureText(text), y = word ? px / 2 + (m.actualBoundingBoxAscent - m.actualBoundingBoxDescent) / 2 : px * 1.28;
      const own = [deep, light][i % 2];
      x.fillStyle = `rgb(${own.slice(0, 3)})`;
      x.fillText(text, c.width / 2, y);
      if (!word) {
        // An emoji is drawn with room to spare and then cut to what was
        // drawn: what its font says of its size is not always so.
        const p = x.getImageData(0, 0, c.width, c.height).data, n = c.width;
        let l = n, t = n, r = -1, b = -1;
        for (let k = 3, at = 0; k < p.length; k += 4, at++) if (p[k] > 8) { const u = at % n, v = (at - u) / n; if (u < l) l = u; if (u > r) r = u; if (v < t) t = v; if (v > b) b = v; }
        const cut = document.createElement("canvas"), cx = cut.getContext("2d", { willReadFrequently: true });
        cut.width = cut.height = px;
        if (r >= l) {
          const wide = r - l + 1, tall = b - t + 1, fit = Math.min(1, (px * 0.96) / Math.max(wide, tall));
          cx.drawImage(c, l, t, wide, tall, (px - wide * fit) / 2, (px - tall * fit) / 2, wide * fit, tall * fit);
        }
        c = cut; x = cx;
      }
      if (!word && themed) tint(x, c, deep, light, range(x.getImageData(0, 0, c.width, c.height).data));
      const pic = { c, wide: c.width / px, i, big: 1, px: Math.round(this.size * ({ prism: 2, lotus: 1.5 }[this.pattern] ?? 1.1) * ratio) };
      // Its animation, if it has one: nothing of it is drawn until that is known.
      if (!word && animated) {
        pic.wait = true;
        file(text).then((data) => {
          if (lot !== this.lot) return;
          if (data) pic.data = data; else pic.wait = false;
          this.drawn = false;
          go();
        });
      }
      return pic;
    });
    this.paint = themed ? { deep, light } : null;
    const box = canvas.getBoundingClientRect(), room = this.size * 0.5;
    // What must stay clear: the words themselves, not the whole of their box.
    const words = (e) => { const r = document.createRange(); r.selectNodeContents(e); return e.matches("h1, h2, a, p") ? r.getBoundingClientRect() : e.getBoundingClientRect(); };
    this.solid = canvas.parentElement.matches(".hero") ? [...document.querySelectorAll("[data-clear]")].map(words).filter((r) => r.width).map((r) => [r.left - box.left, r.top - box.top, r.right - box.left, r.bottom - box.top]) : [];
    this.clear = this.solid.map(([l, t, r, b]) => [l - room, t - room, r + room, b + room]);
    // A pattern is laid out for things this much bigger than they are drawn.
    const plan = { w, h, gap: this.gap, size: this.size * (this.pattern === "pile" ? 1 : this.gap) };
    this.items = PATTERNS[this.pattern in PATTERNS ? this.pattern : "mosaic"](plan, dice(20261), this.pictures.length);
    this.items.forEach((o, i) => Object.assign(o, { px: 0, py: 0, born: this.started ? 0 : (i % 40) * 14 }));
    this.started = true;
    go();
  }

  jump(x, y) {
    const now = performance.now(), trick = NAMES[Math.floor(Math.random() * NAMES.length)];
    for (const o of this.items) {
      const d = Math.hypot((o.sx ?? o.x) - x, (o.sy ?? o.y) - y);
      if (d > this.size * 5.5) continue;
      if (this.pattern === "pile") { o.vy -= 700 * (1 - d / (this.size * 5.5)); o.vx += Math.sign(o.x - x) * 220; }
      else { o.trick = d < this.size ? "pop" : trick; o.from = now + d * 1.1; }
      o.want = true;
    }
    go();
  }

  draw(now, dt) {
    const { ctx, w, h, size } = this;
    ctx.clearRect(0, 0, w, h);
    if (this.pattern === "pile") this.fall(dt);
    else if (!still && Math.random() < dt * 4.5) {
      const o = this.items[Math.floor(Math.random() * this.items.length)];
      if (o && !(o.from + 1300 > now)) { o.trick = NAMES[Math.floor(Math.random() * NAMES.length)]; o.from = now; }
    }
    for (const p of this.pictures) if (p.data) this.play(p, now);
    for (const o of this.items) {
      let { x, y, turn = 0, s = 1 } = o.move ? o.move(still ? 0 : now / 1000, o) : o;
      o.sx = x; o.sy = y;
      if (x < -size * 2 || y < -size * 2 || x > w + size * 2 || y > h + size * 2) continue;
      let wide = 1, tall = 1;
      const u = (now - o.from) / 1100;
      if (u >= 0 && u < 1) {
        const [a, b, c, d, e] = TRICKS[o.trick](u);
        x += a * size; y += b * size; turn += c; wide = d; tall = e;
      }
      if (this.pattern !== "pile") {
        const dx = x - this.pointer.x, dy = y - this.pointer.y, far = Math.hypot(dx, dy), r = size * 1.9;
        const k = far < r ? ((r - far) / r) * size * 0.75 : 0;
        o.px += ((far ? dx / far : 0) * k - o.px) * 0.14;
        o.py += ((far ? dy / far : 0) * k - o.py) * 0.14;
        x += o.px; y += o.py;
        // Smaller, the nearer it is to words.
        for (const [l, t, rt, bt] of this.clear) {
          const gap = Math.max(l - x, x - rt, t - y, y - bt);
          s *= Math.min(1, Math.max(0, gap / (size * 0.35)));
        }
      }
      if (!still) { if (o.age === undefined) o.age = -o.born; o.age += dt * 1000; s *= o.age < 0 ? 0 : back(Math.min(1, o.age / 420)); }
      if (s < 0.02) continue;
      const pic = this.pictures[o.i % this.pictures.length], tallness = size * s * 1.2 * pic.big;
      if (pic.wait) continue;
      ctx.save();
      ctx.translate(x, y); ctx.rotate(turn); ctx.scale(wide, tall);
      ctx.drawImage(o.live && pic.on ? pic.live : pic.c, (-tallness * pic.wide) / 2, -tallness / 2, tallness * pic.wide, tallness);
      ctx.restore();
    }
    this.drawn = true;
  }

  // One animation for each kind of emoji, drawn on a canvas of its own. It
  // plays once round, and then rests; the ones of the kind that play it are
  // chosen as it starts, and the others show the frame it rests at, which
  // is what all of them show while it rests.
  play(p, now) {
    const mine = (o) => o.i % this.pictures.length === p.i;
    if (!p.anim) {
      const c = document.createElement("canvas"), x = c.getContext("2d", { willReadFrequently: !!this.paint });
      c.width = c.height = p.px;
      try {
        p.anim = window.lottie.loadAnimation({ renderer: "canvas", loop: false, autoplay: false, animationData: structuredClone(p.data), rendererSettings: { context: x, clearCanvas: true } });
        // Where it rests: its first frame, unless little of it is there yet
        // (a dragon flies in from the side), and then the frame with most.
        // One that passes the edge of its square fades there, not cut.
        const frames = Math.floor(p.anim.totalFrames), px = p.px;
        let most = -1, best = 0, first = 0, edge = false;
        for (let q = 0; q < 5; q++) {
          const frame = Math.floor((frames * q) / 5);
          p.anim.goToAndStop(frame, true);
          const d = x.getImageData(0, 0, px, px).data;
          let on = 0;
          for (let k = 3, at = 0; k < d.length; k += 4, at++) if (d[k] > 8) { on++; const u = at % px; edge ||= u < 2 || u > px - 3 || at < px * 2 || at >= px * (px - 2); }
          if (!q) first = on;
          if (on > most) { most = on; best = frame; }
        }
        if (edge) {
          const mask = document.createElement("canvas"), mx = mask.getContext("2d"), soft = 0.1;
          mask.width = mask.height = px;
          for (const [a, b] of [[px, 0], [0, px]]) {
            const g = mx.createLinearGradient(0, 0, a, b);
            g.addColorStop(0, "rgba(0,0,0,0)"); g.addColorStop(soft, "#000"); g.addColorStop(1 - soft, "#000"); g.addColorStop(1, "rgba(0,0,0,0)");
            mx.fillStyle = g; mx.fillRect(0, 0, px, px);
            mx.globalCompositeOperation = "destination-in";
          }
          p.mask = mask;
        }
        p.show = (frame) => {
          if (frame === p.shown) return;
          p.shown = frame;
          p.anim.goToAndStop(frame, true);
          if (p.mask) { x.save(); x.setTransform(1, 0, 0, 1, 0, 0); x.globalCompositeOperation = "destination-in"; x.drawImage(p.mask, 0, 0); x.restore(); }
          if (this.paint) tint(x, c, this.paint.deep, this.paint.light, p.range ??= range(x.getImageData(0, 0, px, px).data));
        };
        Object.assign(p, { frames, home: first >= most * 0.6 ? 0 : best });
        p.show(p.home);
      } catch { p.data = null; p.wait = false; return; }
      const first = document.createElement("canvas");
      first.width = first.height = p.px;
      first.getContext("2d").drawImage(c, 0, 0);
      Object.assign(p, { c: first, live: c, wide: 1, big: 0.96, wait: false, rate: p.anim.frameRate, rest: now + 600 + Math.random() * 2400 });
      this.items.filter(mine).forEach((o, k) => { o.age = undefined; o.born = (k % 30) * 16; });
    }
    if (still) return;
    const frame = p.on ? ((now - p.from) / 1000) * p.rate : 0;
    if (p.on && frame < p.frames - 1) {
      // Thirty pictures a second are enough, and half the work. It goes
      // once round, from where it rests and back to there.
      if (Math.floor(frame / 2) !== p.last) { p.last = Math.floor(frame / 2); p.show((p.home + Math.floor(frame)) % p.frames); }
      return;
    }
    if (p.on) { p.on = false; p.rest = now + 500 + Math.random() * 2600; }
    if (now < p.rest) return;
    // Two kinds at a time, and no more.
    if (this.pictures.filter((q) => q.on).length > 1) { p.rest = now + 300; return; }
    const { x, y } = this.pointer, near = this.size * 2.4;
    let any = false;
    for (const o of this.items) if (mine(o)) {
      o.live = !!o.want || Math.hypot((o.sx ?? o.x) - x, (o.sy ?? o.y) - y) < near || Math.random() < 0.3;
      o.want = false;
      any ||= o.live;
    }
    if (any) Object.assign(p, { on: true, from: now, last: -1 });
    else p.rest = now + 800;
  }

  // A pile: circles that fall, touch and roll.
  fall(dt) {
    const { items, w, h } = this, steps = 3, t = Math.min(dt, 0.03) / steps;
    for (let n = 0; n < steps * (still && !this.drawn ? 260 : 1); n++) {
      for (const o of items) {
        if (o === this.held) { o.x = this.pointer.x; o.y = this.pointer.y; continue; }
        const tt = still ? 0.012 : t;
        o.vy += 1900 * tt; o.vx *= 0.999;
        o.x += o.vx * tt; o.y += o.vy * tt; o.turn += o.w * tt;
        if (o.y > h - o.r) { o.y = h - o.r; o.vy *= -0.32; o.vx *= 0.985; o.w = o.vx / o.r; }
        if (o.x < o.r) { o.x = o.r; o.vx = Math.abs(o.vx) * 0.5; }
        if (o.x > w - o.r) { o.x = w - o.r; o.vx = -Math.abs(o.vx) * 0.5; }
        // Words are solid: what falls lands on them.
        for (const [l, t2, r, b] of this.solid) {
          const nx = Math.max(l, Math.min(o.x, r)), ny = Math.max(t2, Math.min(o.y, b));
          let dx = o.x - nx, dy = o.y - ny, far = Math.hypot(dx, dy);
          if (far >= o.r) continue;
          if (!far) { const out = [[o.y - t2, 0, -1], [b - o.y, 0, 1], [o.x - l, -1, 0], [r - o.x, 1, 0]].sort((p, q) => p[0] - q[0])[0]; o.x += out[1] * (out[0] + o.r); o.y += out[2] * (out[0] + o.r); dx = out[1]; dy = out[2]; far = 1; }
          else { o.x = nx + (dx / far) * o.r; o.y = ny + (dy / far) * o.r; }
          const v = (o.vx * dx + o.vy * dy) / far;
          if (v < 0) { o.vx -= (1.32 * v * dx) / far; o.vy -= (1.32 * v * dy) / far; o.vx *= 0.985; o.w = o.vx / o.r; }
        }
      }
      for (let i = 0; i < items.length; i++) for (let j = i + 1; j < items.length; j++) {
        const a = items[i], b = items[j], dx = b.x - a.x, dy = b.y - a.y, far = Math.hypot(dx, dy) || 1, over = a.r + b.r - far;
        if (over <= 0) continue;
        const nx = dx / far, ny = dy / far, fa = a === this.held ? 0 : b === this.held ? 1 : 0.5;
        a.x -= nx * over * fa; a.y -= ny * over * fa; b.x += nx * over * (1 - fa); b.y += ny * over * (1 - fa);
        const v = (b.vx - a.vx) * nx + (b.vy - a.vy) * ny;
        if (v < 0) { const k = v * 0.6; a.vx += nx * k; a.vy += ny * k; b.vx -= nx * k; b.vy -= ny * k; }
        const slide = ((b.vx - a.vx) * -ny + (b.vy - a.vy) * nx) * 0.02;
        a.w += slide; b.w += slide; a.w *= 0.985; b.w *= 0.985;
      }
    }
  }
}

// Where each is: x and y, or `move`, if the pattern itself moves.
const PATTERNS = {
  mosaic({ w, h, size }, _, n) {
    const out = [], gx = size * 1.32, gy = size * 1.16;
    for (let r = -1, y = 0; y < h + size; r++, y = (r + 0.5) * gy) for (let c = -1; c * gx < w + gx; c++) {
      const odd = (r + c * 2 + 300) % 3 === 0;
      out.push({ x: (c + (r & 1 ? 0.5 : 0)) * gx, y, s: odd ? 0.66 : 1, turn: odd ? 0.3 : -0.12, i: (r * 2 + c + 60 * n) % n });
    }
    return out;
  },
  lotus({ w, h, size }, _, n) {
    const out = [{ x: w / 2, y: h / 2, s: 1.5, i: 0 }];
    for (let k = 1, r = size * 1.35; r < Math.hypot(w, h) / 2 + size; k++, r += size * (1 + k * 0.06)) {
      const s = 0.8 + k * 0.06, many = Math.max(6, Math.floor((TAU * r) / (size * s * 1.28) / 6) * 6);
      for (let j = 0; j < many; j++) out.push({ i: k % n, move: (t) => { const a = (j / many) * TAU + (k % 2 ? 0.035 : -0.035) * t + k * 0.26; return { x: w / 2 + Math.cos(a) * r, y: h / 2 + Math.sin(a) * r, turn: a + TAU / 4, s }; } });
    }
    return out;
  },
  // (Close, each is half over the one behind it; wide, none touches another.)
  stacks({ w, h, size, gap: far }, _, n) {
    const out = [], gap = (size / far) * (0.5 + (far - 1) * 2.2), many = Math.ceil((h + size * 2) / gap), cols = Math.ceil(w / (size * 1.42)), wide = w / cols;
    for (let c = 0; c < cols; c++) for (let j = 0; j < many; j++) out.push({ i: c % n, move: (t) => {
      const all = many * gap, y = (((j * gap + (c % 2 ? 1 : 1) * t * (9 + (c * 7) % 11)) % all) + all) % all;
      return { x: (c + 0.5) * wide + Math.sin(t * 0.7 + y * 0.012 + c) * size * 0.1, y: y - size, turn: Math.sin(t * 0.5 + y * 0.01 + c) * 0.12, s: 1.12, z: y };
    } });
    // (The lower one is over the one behind it.)
    out.sorted = true;
    return out;
  },
  sprinkle({ w, h, size }, rnd, n) {
    const out = [];
    for (let k = 0, want = (w * h) / (size * size * 1.05); k < want; k++) {
      let best = null, far = -1;
      for (let q = 0; q < 14; q++) {
        const p = { x: rnd() * (w + size) - size / 2, y: rnd() * (h + size) - size / 2, s: 0.5 + rnd() ** 2 * 0.95 };
        const d = Math.min(...out.map((o) => Math.hypot(o.x - p.x, o.y - p.y) - (o.s + p.s) * size * 0.56), 1e4);
        if (d > far) { far = d; best = p; }
      }
      if (far < 0 && k > 8) continue;
      out.push({ ...best, turn: (rnd() - 0.5) * 1.1, i: k % n });
    }
    return out;
  },
  prism({ w, h, size }, _, n) {
    const out = [], g = 1.42, rings = Math.ceil(Math.log(Math.hypot(w, h) / size / 0.5) / Math.log(g)) + 1, arms = 12;
    for (let k = 0; k < rings; k++) for (let a = 0; a < arms; a++) out.push({ i: (k + (a % 2)) % n, move: (t) => {
      const q = (k + t * 0.055) % rings, r = size * 0.5 * g ** q, mirror = a % 2 ? -1 : 1;
      const angle = (Math.floor(a / 2) / (arms / 2)) * TAU + mirror * (0.27 + 0.05 * Math.sin(t * 0.3 + q)) + (q % 2 > 1 ? 0 : 0) + t * 0.02;
      return { x: w / 2 + Math.cos(angle) * r, y: h / 2 + Math.sin(angle) * r, turn: angle + TAU / 4 + mirror * 0.5, s: Math.min(3.4, (r / size) * 0.5) * Math.min(1, q * 1.5) };
    } });
    return out;
  },
  pile({ w, h, size, gap }, rnd, n) {
    const many = Math.min(46, Math.max(8, Math.round((w * h * 0.34) / (size * size * gap))));
    return Array.from({ length: many }, (_, i) => { const s = 0.72 + rnd() * 0.6; return { i: i % n, s, r: size * s * 0.5, x: size + rnd() * (w - 2 * size), y: -rnd() * h * 1.4 - size, vx: (rnd() - 0.5) * 260, vy: 0, turn: rnd() * 6, w: 0 }; });
  },
};

// ---- all of them, one frame at a time, while any is on the screen
const walls = [...document.querySelectorAll("canvas[data-emoji]")].map((c) => new Wallpaper(c));
let going = false, last = 0;
function go() {
  if (going) return;
  going = true;
  last = performance.now();
  requestAnimationFrame(tick);
}
function tick(now) {
  const dt = Math.min(0.05, (now - last) / 1000);
  last = now;
  let any = false;
  for (const v of walls) if (v.seen && v.items && !(still && v.drawn)) { v.draw(now, dt); any = true; }
  going = any;
  if (any) requestAnimationFrame(tick);
}
document.fonts.load('40px "Bagel Fat One"').catch(() => {}).then(() => walls.forEach((v) => v.lay(true)));

// ---- the visitor's own
const play = document.querySelector("[data-play]");
play?.addEventListener("submit", (e) => e.preventDefault());
play?.addEventListener("input", (e) => {
  const hero = walls[0], f = new FormData(play), root = document.documentElement;
  if (e.target.name === "theme") {
    for (const r of play.elements.theme) root.classList.toggle(r.value, r.checked);
  }
  for (const v of [hero, walls.at(-1)]) v.canvas.dataset.emoji = f.get("emoji");
  hero.canvas.dataset.pattern = f.get("pattern");
  if (f.get("spacing")) hero.canvas.dataset.spacing = f.get("spacing");
  const all = e.target.name === "theme" || e.target.name === "animated";
  if (f.get("animated")) for (const v of walls) { if (f.get("animated") === "yes") v.canvas.dataset.animated = ""; else delete v.canvas.dataset.animated; }
  walls.forEach((v) => { if (all || v === hero || v === walls.at(-1)) { v.started = false; v.lay(true); } });
});
