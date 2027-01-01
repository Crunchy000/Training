// The models: one canvas behind the words, which draws the set whose section
// is on the screen, live, with no film. A model is any .glb file: each object
// of it is a part. In a section with data-motion="build" the parts float
// about and come together as the page is scrolled; with "apart" they start
// together and come away from each other; with "grow" each part grows where
// it stands, from the middle outwards. A section with data-write has
// its words built of bricks instead, and the file is only the bricks. A
// part whose name ends in ~N (cog~7, cog~-7) turns about its own upright, N
// tenths of a radian a second, and one in ~Nx or ~Nz about that line. One
// whose name ends in ^N (mask^22, chip^-8) does not float about: loose, it is
// straight over where it belongs, N hundredths of the model's size, or under
// it, so that layers end in a stack; what goes furthest leaves first.
//
// Without WebGL, and for who asks for less motion, each section shows its
// still picture instead (the class "live" on <html> is this script's). So
// does one whose model is long in coming, does not come, or comes to nothing
// on the screen (its class "flat"), and so do all of them when the scene can
// no longer be drawn ("stopped" on <html>): the drawing is lost, or fails.
const root = document.documentElement;
const canvas = document.querySelector("canvas.models");
const sections = [...document.querySelectorAll("[data-model]")];

// ---- the words: every heading of a story starts a step, shown in its turn
for (const s of sections) {
  const steps = s.querySelector(".steps"), story = s.querySelector(".story");
  for (const h of [...story.querySelectorAll("h1, h2, h3")]) {
    const step = document.createElement("div");
    step.className = "step";
    for (let e = h, next; e; e = next) {
      next = e.nextElementSibling;
      step.append(e);
      if (/^H[1-3]$/.test(next?.tagName)) break;
    }
    steps.append(step);
  }
  if (!story.textContent.trim()) story.remove();
  s.style.setProperty("--steps", steps.querySelectorAll(".step").length);
}
// Which step it is, as the page is scrolled.
const turn = () => {
  for (const s of sections) {
    const r = s.getBoundingClientRect(), list = [...s.querySelectorAll(".step")];
    const first = s.classList.contains("first") ? 0.1 : -0.01, p = -r.top / Math.max(1, r.height - innerHeight);
    const i = r.top > innerHeight * 0.5 || p < first ? -1 : Math.min(list.length - 1, Math.max(0, Math.floor(((p - first) / (1 - first)) * list.length)));
    list.forEach((e, k) => { e.classList.toggle("now", k === i); e.classList.toggle("past", k < i); });
  }
};
addEventListener("scroll", turn, { passive: true });
addEventListener("resize", turn);
turn();

const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v));
const ease = (v) => v * v * (3 - 2 * v), out = (v, n) => 1 - (1 - v) ** n; // out: fast at first, and slower to the end

async function start() {
  const T = await import("./three.js");
  const V = (x = 0, y = 0, z = 0) => new T.Vector3(x, y, z);
  const small = matchMedia("(max-width: 760px)");
  const renderer = new T.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: "high-performance" });
  renderer.toneMapping = T.NeutralToneMapping;
  renderer.toneMappingExposure = 1.05;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = T.PCFSoftShadowMap;
  // What stops it: for good (`dead`), or until the browser gives the drawing back.
  let dead = false;
  const stop = (why, last = true) => { if (why) console.error(`models: ${why}`); dead ||= last; root.classList.add("stopped"); };
  canvas.addEventListener("webglcontextlost", (e) => { e.preventDefault(); stop("", false); });
  canvas.addEventListener("webglcontextrestored", () => { if (!dead) { scene.environment = lit(); root.classList.remove("stopped"); } });
  renderer.debug.onShaderError = () => stop("a shader was refused");
  renderer.autoClear = false;
  const lit = () => new T.PMREMGenerator(renderer).fromScene(new T.RoomEnvironment(), 0.04).texture; // the light of a room, from every side

  const loader = new T.GLTFLoader();
  // A model's own textures, made without a blob: address, which the site's
  // Content-Security-Policy would not load.
  loader.register((parser) => {
    parser.loadImageSource = async (i) => {
      const d = parser.json.images[i];
      const data = d.bufferView === undefined ? await (await fetch(d.uri)).blob() : new Blob([await parser.getDependency("bufferView", d.bufferView)], { type: d.mimeType });
      const t = new T.Texture(await createImageBitmap(data, { imageOrientation: "none", premultiplyAlpha: "none", colorSpaceConversion: "none" }));
      t.flipY = false;
      t.needsUpdate = true;
      return t;
    };
    return { name: "LEMMAS_textures" };
  });

  // The same numbers on every visit, so that a page looks as it did.
  const dice = (seed) => () => (seed = (seed * 48271) % 2147483647) / 2147483647;

  // ---- words in bricks (data-write): the file has the bricks, 2 studs deep
  // and 1, 2, 4, 6 and 8 long, each an object named by its size (2x1 ... 2x8),
  // and the words are laid with them: the page's own letters, as heavy as
  // they come, a stud for each dot across and a course for each dot up, in
  // stripes of colour from the ground.
  const STUD = 0.08, COURSE = 0.096, HIGH = 16, STRIPES = ["#2456c8", "#3fa35b", "#ffc42e", "#e2402f"];
  async function written(kit, words) {
    const model = new T.Group(), paints = new Map();
    const brick = (long, x, y, paint) => {
      const o = kit.getObjectByName(`2x${long}`).clone(true);
      o.traverse((c) => {
        if (!c.isMesh) return;
        if (!paints.has(paint)) { const m = c.material.clone(); m.color.set(paint); paints.set(paint, m); }
        c.material = paints.get(paint);
      });
      o.position.set((x + long / 2) * STUD, y * COURSE, 0);
      model.add(o);
    };
    // A row of studs from x, as the longest bricks that fit; every other
    // course starts with a short one, so that no join is over another.
    const row = (x, long, y, paint) => {
      const lay = (n) => { brick(n, x, y, paint); x += n; long -= n; };
      if (y % 2 && long > 2) lay(long % 2 ? 1 : 2);
      while (long > 0) lay([8, 6, 4, 2, 1].find((n) => n <= long));
    };
    const lines = [];
    for (const word of words.toUpperCase().trim().slice(0, 36).split(/\s+/).filter(Boolean)) {
      if (lines.length && lines.at(-1).length + word.length < (small.matches ? 5 : 7)) lines[lines.length - 1] += ` ${word}`;
      else lines.push(word);
    }
    // The letters, drawn small: a course of bricks is 8 dots of the drawing
    // high, and a stud as many across as it is wider or narrower than that.
    const family = getComputedStyle(document.body).fontFamily;
    await document.fonts.load(`800 40px ${family}`, words.toUpperCase()).catch(() => {});
    const UP = 8, ACROSS = (UP * STUD) / COURSE, rows = HIGH + 2;
    const pen = Object.assign(document.createElement("canvas"), { width: 2048, height: rows * UP }).getContext("2d", { willReadFrequently: true });
    pen.font = `800 100px ${family}`;
    pen.font = `800 ${(100 * HIGH * UP) / (pen.measureText("H").actualBoundingBoxAscent || 70)}px ${family}`;
    const drawn = lines.map((line) => {
      // (Each letter starts on a stud, and a stud is left between two.)
      pen.clearRect(0, 0, 2048, rows * UP);
      let x = ACROSS;
      for (const c of line) {
        pen.fillText(c, x, (HIGH + 1) * UP);
        x = Math.ceil((x + pen.measureText(c).width) / ACROSS + (c === " " ? 0 : 0.6)) * ACROSS;
      }
      const wide = Math.min(Math.ceil(x / ACROSS), Math.floor(2048 / ACROSS)), ink = pen.getImageData(0, 0, 2048, rows * UP).data, studs = [];
      for (let r = 0; r < rows; r++) {
        const on = [];
        for (let i = 0; i < wide; i++) {
          let sum = 0, n = 0;
          for (let py = r * UP; py < (r + 1) * UP; py++) for (let px = Math.round(i * ACROSS); px < Math.round((i + 1) * ACROSS); px++, n++) sum += ink[(py * 2048 + px) * 4 + 3];
          on.push(sum > n * 255 * 0.5);
        }
        studs.push(on);
      }
      return { wide, studs };
    });
    // The last line stands on the ground, and the others over it.
    let y = 0;
    [...drawn].reverse().forEach(({ wide, studs }) => {
      studs.reverse().forEach((on, r) => {
        const paint = STRIPES[Math.min(STRIPES.length - 1, Math.max(0, Math.floor(((r - 1) / HIGH) * STRIPES.length)))];
        for (let i = 0; i < wide; i++) {
          if (!on[i]) continue;
          let run = 1;
          while (on[i + run]) run++;
          row(i - wide / 2, run, y + r, paint);
          i += run;
        }
      });
      y += rows + 2;
    });
    // (What nothing is under is left as it is: a headline may float.)
    const box = new T.Box3().setFromObject(model);
    model.position.y = -box.min.y;
    model.updateMatrixWorld(true);
    return model;
  }

  // ---- a model as its parts, each drawn with all others that look the same
  async function load(section) {
    const file = (await loader.loadAsync(section.dataset.model)).scene;
    file.updateMatrixWorld(true);
    const model = section.dataset.write?.trim() ? await written(file, section.dataset.write) : file;
    model.updateMatrixWorld(true);
    let top = model;
    while (top.children.length === 1 && !top.isMesh) top = top.children[0];
    const box = new T.Box3().setFromObject(model), ball = box.getBoundingSphere(new T.Sphere());
    const unit = 3 / ball.radius; // Each model is as large as the next.
    const rnd = dice(20261 + sections.indexOf(section)), parts = [], looks = new Map();
    const centre = V(ball.center.x, box.min.y, ball.center.z), height = (box.max.y - box.min.y) * unit;
    for (const o of top.isMesh ? [top] : top.children) {
      const b = new T.Box3().setFromObject(o);
      if (b.isEmpty()) continue;
      const mid = b.getCenter(V());
      const part = { home: mid.clone().sub(centre).multiplyScalar(unit), low: (b.min.y - box.min.y) * unit, tall: (b.max.y - b.min.y) * unit, spin: +(o.name.match(/~(-?\d+)[xyz]?$/)?.[1] ?? 0) / 10, about: o.name.at(-1), lift: o.name.match(/\^(-?\d+)$/)?.[1] ?? null, off: V(), push: V() };
      const back = new T.Matrix4().makeTranslation(-mid.x, -mid.y, -mid.z);
      o.traverse((c) => {
        if (!c.isMesh) return;
        const list = Array.isArray(c.material) ? c.material : [c.material];
        const key = `${c.geometry.uuid} ${list.map((m) => m.uuid)}`;
        if (!looks.has(key)) looks.set(key, { geometry: c.geometry, material: c.material, of: [] });
        looks.get(key).of.push([part, back.clone().multiply(c.matrixWorld)]);
      });
      parts.push(part);
    }
    const wide = Math.max(...parts.map((p) => Math.hypot(p.home.x, p.home.z)), 0.01);
    const build = section.dataset.motion !== "apart", grow = section.dataset.motion === "grow";
    const furthest = Math.max(1, ...parts.map((p) => Math.abs(p.lift ?? 0)));
    for (const p of parts) {
      const a = rnd() * Math.PI * 2, r = 2.4 + rnd() * 4.2;
      // Where a part is when it is loose.
      if (build) p.away = V(Math.cos(a) * r * 1.1, rnd() * 4, Math.sin(a) * r);
      else {
        p.away = V(p.home.x * 2.15, (p.home.y - height * 0.2) * 2.3 + (p.low > 0.02 ? 1.2 : -0.5), p.home.z * 2.15).add(V(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5));
        p.gone = p.away.clone().multiplyScalar(1.5 + rnd()).add(V(0, (rnd() - 0.4) * 5, 0));
      }
      p.turn = new T.Quaternion().setFromEuler(new T.Euler((rnd() - 0.5) * 5, (rnd() - 0.5) * 6, (rnd() - 0.5) * 5));
      p.wave = rnd() * 7;
      if (p.lift !== null && !grow) {
        p.away = p.home.clone().add(V(0, p.lift * 0.06, 0));
        p.gone = V(p.home.x * (1.3 + rnd()), p.away.y * (1.5 + rnd() * 0.8) + (rnd() - 0.4) * 2, p.home.z * (1.3 + rnd()));
      }
      // When its turn comes. Built: the lowest first, and among those the
      // nearest. Taken apart: the highest and the outermost first, and what
      // the rest stands on (a floor, a pavement) last of all.
      const h = p.low / Math.max(height, 0.01), d = Math.hypot(p.home.x, p.home.z) / wide, ground = p.low < height * 0.02 && p.tall < height * 0.06;
      // Grown: what is on the ground, then outwards from the middle.
      p.at = grow ? (p.low < height * 0.02 ? rnd() * 0.03 : 0.3 + d * 0.62 + h * 0.05 + rnd() * 0.03) : build ? h * 0.82 + (Math.atan2(p.home.z, p.home.x) / Math.PI + 1) * 0.06 + rnd() * 0.06 : ground ? 0.86 + rnd() * 0.14 : ((1 - h) * 0.62 + (1 - d) * 0.3 + rnd() * 0.08) * 0.86;
      // (The further it goes, the sooner it leaves, so that none goes through another.)
      if (p.lift !== null && !grow) p.at = ((build ? Math.abs(p.lift) / furthest : 1 - Math.abs(p.lift) / furthest) * 0.96 + rnd() * 0.04) * 0.9;
    }
    const group = new T.Group();
    for (const l of looks.values()) {
      // (A picture seen nearly edge on is still sharp.)
      for (const m of [l.material].flat()) { m.envMapIntensity = 1; m.side = T.DoubleSide; m.shadowSide = T.FrontSide; if (m.map) m.map.anisotropy = 8; }
      l.mesh = new T.InstancedMesh(l.geometry, l.material, l.of.length);
      l.mesh.castShadow = l.mesh.receiveShadow = true;
      l.mesh.frustumCulled = false;
      group.add(l.mesh);
    }
    // (What is wide and all but flat, a board, is seen from further on a phone, where it would not fit across.)
    return { section, parts, looks: [...looks.values()], group, unit, height, build, grow, words: model !== file, turn: 0, flat: model === file ? clamp(1 - height / 1.2) : 0 };
  }

  // ---- the light, and what it falls on
  const scene = new T.Scene();
  scene.environment = lit();
  const sun = new T.DirectionalLight("#fff3e0", 2.6);
  sun.castShadow = true;
  sun.shadow.mapSize.setScalar(small.matches ? 1024 : 2048);
  Object.assign(sun.shadow.camera, { left: -6, right: 6, top: 6, bottom: -6, near: 1, far: 30 });
  sun.shadow.bias = -0.0004;
  sun.shadow.normalBias = 0.012;
  sun.shadow.radius = 5;
  const floor = new T.Mesh(new T.PlaneGeometry(60, 60).rotateX(-Math.PI / 2), new T.ShadowMaterial({ opacity: 0.2 }));
  floor.receiveShadow = true;
  floor.position.y = -0.005;
  const rnd = dice(99), stars = new T.Points(new T.BufferGeometry().setAttribute("position", new T.BufferAttribute(new Float32Array(Array.from({ length: 700 }, () => { const v = V(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5).normalize().multiplyScalar(26 + rnd() * 20); return [v.x, v.y, v.z]; }).flat()), 3)), new T.PointsMaterial({ color: "#cdd8ff", size: 1.7, sizeAttenuation: false, transparent: true, opacity: 0.85 }));
  scene.add(sun, sun.target, floor, stars);

  const camera = new T.PerspectiveCamera(30, 1, 0.5, 120);
  let w = 0, h = 0;
  const size = () => {
    if (w === canvas.clientWidth && h === canvas.clientHeight) return;
    w = canvas.clientWidth; h = canvas.clientHeight;
    renderer.setPixelRatio(Math.min(devicePixelRatio, small.matches ? 1.5 : 2));
    renderer.setSize(w, h, false);
  };

  // ---- the pointer: parts get out of its way, and a drag turns the model
  const hover = matchMedia("(hover: hover)").matches, mouse = { x: 9, y: 9, drag: null };
  addEventListener("pointermove", (e) => {
    if (e.pointerType === "mouse") { mouse.x = (e.clientX / innerWidth) * 2 - 1; mouse.y = 1 - (e.clientY / innerHeight) * 2; }
    if (mouse.drag) { mouse.drag.turn += (e.clientX - mouse.at) * 0.006; mouse.at = e.clientX; }
  }, { passive: true });
  root.addEventListener("pointerleave", () => { mouse.x = 9; });
  for (const s of sections) s.addEventListener("pointerdown", (e) => { mouse.drag = sets.get(s); mouse.at = e.clientX; });
  for (const up of ["pointerup", "pointercancel"]) addEventListener(up, () => { mouse.drag = null; });

  const sets = new Map();
  const asked = new Set();
  const ask = (s) => {
    if (!s || asked.has(s)) return;
    asked.add(s);
    // (Its picture meanwhile, if it is long in coming.)
    const late = setTimeout(() => s.classList.add("flat"), 2500);
    load(s).then((m) => { sets.set(s, m); s.classList.remove("flat"); }).catch((e) => { console.error(`models: ${s.id}: ${e.message}`); s.classList.add("flat"); }).finally(() => clearTimeout(late));
  };
  // Has anything come of a frame? (Some lines across it, for what is not clear.)
  const line = { of: null };
  const anything = () => {
    const gl = renderer.getContext(), wide = gl.drawingBufferWidth, high = gl.drawingBufferHeight;
    if (line.of?.length !== wide * 4) line.of = new Uint8Array(wide * 4);
    for (let i = 1; i < 16; i++) {
      gl.readPixels(0, Math.floor((high * i) / 16), wide, 1, gl.RGBA, gl.UNSIGNED_BYTE, line.of);
      for (let k = 3; k < line.of.length; k += 4) if (line.of[k]) return true;
    }
    return false;
  };

  const M = new T.Matrix4(), W = new T.Matrix4(), Q = new T.Quaternion(), P = V(), S = V(), ray = new T.Ray(), near = V(), to = V(), none = new T.Quaternion();
  function draw(m, now, shift, p) {
    const space = m.section.classList.contains("space"), phone = small.matches;
    // How far it is: what is before and after is for looking at it.
    // (What grows has its ground from the start.)
    const all = m.grow ? 0.25 + clamp((p - 0.1) / 0.72) * 0.75 : m.build ? out(clamp((p - 0.3) / 0.66), 1.3) : clamp((p - 0.24) / 0.5), gone = m.build ? 0 : ease(clamp((p - 0.74) / 0.26));
    // (Words end up facing whoever reads them.)
    const yaw = (m.words ? -0.95 + p * 1.2 : m.build ? -0.7 + p * 1.5 : 0.5 + p * 1.1) + m.turn + (hover && mouse.x < 2 ? mouse.x * 0.06 : 0);
    const loose = m.grow ? 1 - ease(clamp((p - 0.04) / 0.3)) : m.build ? 1 - ease(clamp((p - 0.14) / 0.36)) : all;
    const tilt = m.grow ? 0.5 - p * 0.14 : m.build ? 0.3 - loose * 0.1 : 0.52 - p * 0.2;
    const far = (phone ? 17.5 * (1 + m.flat * (0.65 + 0.2 * (m.build ? 1 - loose : 1 - all))) : m.build ? 12 : 11.2) * (m.words ? (phone ? 1.42 : 1.02) : 1) + (m.grow ? 0 : m.build ? loose * 2 : all * 7);
    // How far it has gone to its place beside the words, from under the name.
    const beside = 1 - (m.section.classList.contains("first") ? 1 - ease(clamp((p - 0.04) / 0.2)) : 0);
    // (A stack is looked at in the middle of what it is now, from its lowest layer to its highest part,
    // or from above that while the name is over it.)
    let low = Infinity, high = -Infinity;
    if (!m.grow) for (const q of m.parts) if (q.lift !== null) {
      const u = clamp((all * 1.28 - q.at) / 0.28), y = q.home.y + (q.away.y - q.home.y) * (m.build ? 1 - out(u, 3) : ease(u));
      low = Math.min(low, y); high = Math.max(high, y);
    }
    const eye = high > low ? (low + high) / 2 + (phone ? 0 : 1.1 * (1 - beside)) : m.grow ? m.height * 0.3 : m.build ? 1.15 + loose * 1.5 : m.height * 0.33;
    camera.position.set(Math.sin(yaw) * Math.cos(tilt) * far, eye + Math.sin(tilt) * far, Math.cos(yaw) * Math.cos(tilt) * far);
    camera.lookAt(0, eye, 0);
    camera.aspect = w / h;
    // The model is beside the words, or above them on a phone, and goes up
    // and down with its section.
    camera.setViewOffset(w, h, phone ? 0 : -w * 0.17 * beside, -shift + (phone ? h * 0.13 * beside : 0), w, h);
    camera.updateMatrixWorld();
    mouse.x < 2 && mouse.drag !== m ? ray.set(camera.position, near.set(mouse.x, mouse.y, 0.5).unproject(camera).sub(camera.position).normalize()) : ray.direction.set(0, 0, 0);

    for (const q of m.parts) {
      // Its own time, from 0 (loose, if it is being built) to 1.
      // (A part that is built sets off fast, and comes to rest slowly.)
      const u = clamp((all * 1.28 - q.at) / 0.28), k = out(u, 3), lift = (1 - u) ** 1.5 * 0.55;
      const free = m.grow ? 0 : m.build ? 1 - k : ease(u), size = m.grow ? back(u) : 1, straight = q.lift !== null && !m.grow;
      // (What grows, grows from its foot.)
      if (m.grow) P.copy(q.home).setY(q.home.y - (q.tall / 2) * (1 - size));
      else if (m.build) P.copy(q.home).setY(q.home.y + (straight ? 0 : lift)).lerp(q.away, 1 - k);
      else P.copy(q.home).lerp(q.away, ease(u)).lerp(q.gone, gone);
      const t = now * 0.0006 + q.wave;
      P.y += Math.sin(t) * (straight ? 0.05 : 0.13) * free;
      if (!straight) P.x += Math.cos(t * 0.8) * 0.07 * free;
      // (What goes straight up stays level, until it is gone.)
      Q.copy(none).slerp(q.turn, straight ? gone * 0.3 : m.build ? free : free * 0.16 + gone * 0.5);
      if (free > 0.01 && !straight) Q.multiply(W2(q, t, free));
      // What turns, turns: about its own upright, as fast as its name says.
      if (q.spin) Q.multiply(spin.setFromAxisAngle(axis.set(+(q.about === "x"), +!/[xz]/.test(q.about), +(q.about === "z")), now * 0.001 * q.spin));
      // Out of the pointer's way, and slowly back.
      to.set(0, 0, 0);
      if (ray.direction.lengthSq() > 0) {
        ray.closestPointToPoint(P, near);
        const d = near.distanceTo(P), r = 0.5 + free * 0.7;
        if (d < r) to.subVectors(P, near).setLength((r - d) * (0.14 + free * 0.9));
      }
      q.push.lerp(to, 0.12);
      P.add(q.push);
      q.matrix = (q.matrix ?? new T.Matrix4()).compose(P, Q, S.setScalar(m.unit * size));
    }
    for (const l of m.looks) {
      l.of.forEach(([q, own], i) => l.mesh.setMatrixAt(i, M.multiplyMatrices(q.matrix, own)));
      l.mesh.instanceMatrix.needsUpdate = true;
    }
    sun.color.set(space ? "#ffffff" : "#fff3e0");
    sun.intensity = space ? 3.4 : 2.4;
    scene.environmentIntensity = space ? 0.38 : 0.72;
    sun.position.set(space ? -7 : 5, space ? 7 : 11, space ? 6 : 6).applyAxisAngle(V(0, 1, 0), yaw);
    floor.visible = m.build || !space;
    floor.material.opacity = 0.24 * (1 - loose);
    stars.visible = space;
    stars.rotation.y = now * 0.000012;
    scene.add(m.group);
    renderer.clearDepth();
    renderer.render(scene, camera);
    scene.remove(m.group);
  }
  const spin = new T.Quaternion(), axis = V(), back = (u) => 1 + 2.70158 * (u - 1) ** 3 + 1.70158 * (u - 1) ** 2; // a little too far, and back
  const W2 = (q, t, free) => spin.setFromAxisAngle(axis.set(Math.sin(q.wave), Math.cos(q.wave * 2), Math.sin(q.wave * 3)).normalize(), Math.sin(t * 0.7) * 0.35 * free);

  const frame = (now) => {
    if (dead) return;
    requestAnimationFrame(frame);
    try { if (!renderer.getContext().isContextLost()) paint(now); } catch (e) { stop(e.message); }
  };
  function paint(now) {
    size();
    renderer.clear();
    sections.forEach((s, i) => {
      const r = s.getBoundingClientRect();
      if (r.top > h * 2.5 || r.bottom < -h) return;
      ask(s);
      ask(sections[i + 1]);
      if (r.top >= h || r.bottom <= 0 || !sets.has(s)) return;
      const m = sets.get(s), p = clamp(-r.top / Math.max(1, r.height - h));
      // (A little behind the page, so that a turn of the wheel is no jerk.)
      m.p = m.p === undefined ? p : m.p + (p - m.p) * 0.14;
      // Only inside its own section: two may be on the screen.
      const top = Math.max(0, r.top), bottom = Math.min(h, r.bottom);
      renderer.setScissorTest(true);
      renderer.setScissor(0, h - bottom, w, bottom - top);
      draw(m, now, r.top > 0 ? r.top : Math.min(0, r.bottom - h), m.p);
      renderer.setScissorTest(false);
      // Once for each model, while all of it is on the screen: if nothing is
      // there, frame after frame, its picture is.
      if (!m.seen && r.top <= 0 && r.bottom >= h && (m.build || m.grow || m.p < 0.6)) {
        m.seen = anything();
        if (!m.seen && (m.blank = (m.blank ?? 0) + 1) > 6) { console.error(`models: ${s.id}: nothing was drawn`); sets.delete(s); s.classList.add("flat"); }
      }
      root.classList.add("drawn");
    });
  }
  requestAnimationFrame(frame);
}

if (canvas && sections.length && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
  root.classList.add("live");
  start().catch((e) => { console.error(`models: ${e.message}`); root.classList.remove("live"); });
}
