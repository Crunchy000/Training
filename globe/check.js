// What this browser does with each thing the globe needs (globe.js), as text.
(function () {
  var out = document.getElementById("out"), lines = [];
  function line(text, ok) { lines.push(text); var s = document.createElement("span"); s.textContent = text + "\n"; if (ok === true) s.className = "good"; if (ok === false) s.className = "bad"; out.appendChild(s); }
  out.textContent = "";
  addEventListener("error", function (e) { line("ERROR " + (e.message || (e.target && (e.target.src || e.target.href)) || e.type), false); }, true);
  addEventListener("unhandledrejection", function (e) { line("REJECTED " + (e.reason && e.reason.message || e.reason), false); });
  document.getElementById("copy").onclick = function () { var t = lines.join("\n"); if (navigator.clipboard) navigator.clipboard.writeText(t).then(function () { line("(copied)"); }, function () { line("(could not copy: take a screenshot)"); }); else line("(no clipboard here: take a screenshot)"); };

  line("browser: " + navigator.userAgent);
  line("screen: " + innerWidth + " x " + innerHeight + " at " + devicePixelRatio);
  function supports(p, v) { try { return CSS.supports(p, v); } catch (e) { return "no CSS.supports"; } }
  line("css: svh " + supports("height", "100svh") + ", mask " + supports("mask-image", "url(x.png)") + ", -webkit-mask " + supports("-webkit-mask-image", "url(x.png)") + ", color-mix " + supports("color", "color-mix(in srgb, red 50%, blue)") + ", translate " + supports("translate", "10px 10px"));
  line("less motion asked for: " + matchMedia("(prefers-reduced-motion: reduce)").matches);

  // ---- a plain canvas
  try {
    var c2 = document.createElement("canvas"); c2.width = c2.height = 64;
    var c = c2.getContext("2d"); c.fillStyle = "#8fb2ff"; c.beginPath(); c.arc(32, 32, 10, 0, 7); c.fill();
    var d = c.getImageData(0, 0, 64, 64).data, n = 0; for (var i = 3; i < d.length; i += 4) if (d[i]) n++;
    line("plain canvas: drew " + n + " pixels (about 314 is right)", n > 100);
  } catch (e) { line("plain canvas FAILED: " + e.message, false); }

  // ---- WebGL, as the globe uses it: points with a size, and lines
  try {
    var cv = document.createElement("canvas"); cv.width = cv.height = 64;
    var gl = cv.getContext("webgl", { alpha: true, antialias: true, premultipliedAlpha: true }) || cv.getContext("experimental-webgl");
    if (!gl) line("WebGL: none (the globe then uses the plain canvas)", false);
    else {
      var info = gl.getExtension("WEBGL_debug_renderer_info");
      line("WebGL: " + gl.getParameter(gl.VERSION) + (gl.isContextLost() ? " BUT LOST" : ""), !gl.isContextLost());
      line("drawn by: " + (info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER)));
      var range = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE); line("largest point: " + (range ? range[1] : "?") + " pixels (the globe wants 24)", range && range[1] >= 24);
      var make = function (type, text) { var s = gl.createShader(type); gl.shaderSource(s, text); gl.compileShader(s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error("shader: " + gl.getShaderInfoLog(s)); return s; };
      var p = gl.createProgram();
      gl.attachShader(p, make(gl.VERTEX_SHADER, "attribute vec3 at; uniform float size; varying float face; void main() { gl_Position = vec4(at.xy, 0.0, 1.0); face = at.z; gl_PointSize = max(1.0, size * smoothstep(0.0, 0.55, abs(at.z))); }"));
      gl.attachShader(p, make(gl.FRAGMENT_SHADER, "precision mediump float; uniform vec3 colour; varying float face; void main() { float round = 1.0 - smoothstep(0.36, 0.5, length(gl_PointCoord - 0.5)); gl_FragColor = vec4(colour, 1.0) * round * face; }"));
      gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error("program: " + gl.getProgramInfoLog(p));
      gl.useProgram(p); line("shaders: compiled and linked", true);
      gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, -0.8, -0.8, 1, 0.8, 0.8, 1]), gl.STATIC_DRAW);
      var at = gl.getAttribLocation(p, "at"); gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, 3, gl.FLOAT, false, 12, 0);
      gl.uniform1f(gl.getUniformLocation(p, "size"), 20); gl.uniform3f(gl.getUniformLocation(p, "colour"), 0.5, 0.7, 1);
      gl.viewport(0, 0, 64, 64); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT); gl.enable(gl.BLEND); gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      var count = function () { var px = new Uint8Array(64 * 64 * 4), k = 0; gl.readPixels(0, 0, 64, 64, gl.RGBA, gl.UNSIGNED_BYTE, px); for (var j = 3; j < px.length; j += 4) if (px[j]) k++; return k; };
      gl.drawArrays(gl.POINTS, 0, 1); var dots = count();
      line("WebGL point: drew " + dots + " pixels (about 300 is right)", dots > 80);
      gl.clear(gl.COLOR_BUFFER_BIT); gl.drawArrays(gl.LINE_STRIP, 1, 2); var ln = count();
      line("WebGL line: drew " + ln + " pixels (50 or more is right)", ln > 20);
      line("WebGL error code: " + gl.getError() + " (0 is right)");
    }
  } catch (e) { line("WebGL FAILED: " + e.message, false); }

  // ---- the files, and a script that is a module
  function got(name) { return fetch(name).then(function (r) { return r.text().then(function (t) { line("file " + name + ": " + r.status + ", " + t.length + " characters", r.ok); }); }, function (e) { line("file " + name + " FAILED: " + e.message, false); }); }
  got("globe.js").then(function () { return got("land.js"); }).then(function () { return got("motion.js"); }).then(function () {
    var s = document.createElement("script"); s.type = "module"; s.textContent = 'import { STEP, LAND } from "./land.js"; window.dispatchEvent(new CustomEvent("module-ran", { detail: STEP + " degrees, " + LAND.length + " characters of land" }));';
    var ran = false; addEventListener("module-ran", function (e) { ran = true; line("module script: ran, " + e.detail, true); });
    document.head.appendChild(s);
    setTimeout(function () { if (!ran) line("module script: DID NOT RUN", false); page(); }, 1500);
  });

  // ---- and the page itself
  function page() {
    var f = document.createElement("iframe"); f.src = "freight/"; f.title = "The page with the globe"; document.body.appendChild(f);
    line("the page with the globe is loading below: 7 seconds...");
    setTimeout(function () {
      try {
        var doc = f.contentDocument, cls = doc.documentElement.className, cvs = doc.querySelector("canvas.globe"), st = doc.querySelector(".globe-still");
        line("page: classes \"" + cls + "\"", /\blive\b/.test(cls));
        line("page: canvas " + (cvs ? cvs.clientWidth + " x " + cvs.clientHeight + " shown, " + cvs.width + " x " + cvs.height + " drawn, display " + f.contentWindow.getComputedStyle(cvs).display : "MISSING"));
        line("page: names on the globe: " + doc.querySelectorAll(".chip").length + ", of which in view " + doc.querySelectorAll(".chip:not(.far)").length);
        line("page: still picture " + (st ? "display " + f.contentWindow.getComputedStyle(st).display : "not in this page yet"));
        if (cvs && !/\blive\b/.test(cls) === false) { try { var g2 = cvs.getContext("2d"); line("page: drawn " + (g2 ? "on the plain canvas" : "with WebGL")); } catch (e) { line("page: " + e.message); } }
      } catch (e) { line("page FAILED: " + e.message, false); }
      line("done.");
    }, 7000);
  }
})();
