// The gradient a visitor chose, put on <html> before anything is drawn
// (chooser.js is where it is chosen). It is in the address, after the #, so
// that a link keeps it, and in this browser for the next visit. (A page of
// one piece of work has its own gradient: it takes only the dark or light.)
//   #g=night-fade&form=halo&ground=light      or colours of one's own:
//   #g=ff8800,2200ff
(function () {
  var root = document.documentElement;
  if (!root.hasAttribute("data-choose")) return;
  var words = location.hash.indexOf("g=") > 0 ? location.hash.slice(1) : "";
  try { words = words || localStorage.getItem("gradient:" + root.dataset.name) || ""; } catch (e) {}
  root.dataset.first = root.className + "|" + root.dataset.form;
  if (!words) return;
  var q = new URLSearchParams(words), g = q.get("g") || "", form = q.get("form"), ground = q.get("ground");
  if (root.dataset.choose === "ground") g = form = "";
  if (/^[a-z0-9-]+$/.test(g)) root.className = root.className.replace(/(^| )g-[^ ]+/, " g-" + g).trim();
  else if (/^[0-9a-f]{6}(,[0-9a-f]{6}){1,2}$/.test(g)) root.dataset.own = g;
  if (/^[a-z]+$/.test(form || "")) root.dataset.form = form;
  if (ground === "light" || ground === "dark") { root.classList.remove("light", "dark"); root.classList.add(ground); }
})();
