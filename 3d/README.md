# Loose Parts: 3D in the page

**Live:** <https://crunchy000.github.io/Training/3d/>

A page whose models are drawn live as it is scrolled, with no video: a house
of 212 bricks that builds itself, and a moon base that comes apart. Parts get
out of the pointer's way, and a drag turns the model. Who asks for less
motion, or has no WebGL, sees a still picture of each and all the words.

It is the `looseparts` site template of Lab
(`core/aws/samples/sites/looseparts`), with the words and files that are in
tables there written into the page here. Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html`, `site.css` | the page |
| `models.js` | loads each `.glb` file, takes every object of it as a part, and moves the parts with the scroll |
| `motion.js` | how far each section is scrolled (`--p`), and the heading as wide as the page |
| `three.js` | the parts of [three.js](https://threejs.org) that `models.js` uses, as one file (MIT) |
| `house.glb`, `moonbase.glb` | the models, and `.webp` their still pictures |
| `fonts/bricolage.woff2` | Bricolage Grotesque (SIL Open Font License) |

The models are made with the [Brick Kit](https://kenney.nl/assets/brick-kit)
and the [Space Kit](https://kenney.nl/assets/space-kit) by Kenney
(Creative Commons Zero).
