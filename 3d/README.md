# 3D in the page: one template, eight models

**Live:** <https://crunchy000.github.io/Training/3d/>

Eight pages whose model is drawn live as the page is scrolled, with no video.
A house of 212 bricks builds itself; a moon base, a furnished flat, a factory
line, a street of town houses, a shop, a V8 and a turbofan come apart. Parts get out of the
pointer's way, and a drag turns the model. Who asks for less motion, or has
no WebGL, sees a still picture and all the words.

| Page | Model | Made with |
|---|---|---|
| [`house/`](https://crunchy000.github.io/Training/3d/house/) | a brick house | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`moonbase/`](https://crunchy000.github.io/Training/3d/moonbase/) | a moon base | Kenney's [Space Kit](https://kenney.nl/assets/space-kit) |
| [`flat/`](https://crunchy000.github.io/Training/3d/flat/) | a furnished flat | Kenney's [Furniture Kit](https://kenney.nl/assets/furniture-kit) |
| [`works/`](https://crunchy000.github.io/Training/3d/works/) | a factory line | Kenney's [Factory Kit](https://kenney.nl/assets/factory-kit) |
| [`street/`](https://crunchy000.github.io/Training/3d/street/) | five town houses | Kenney's [Modular Buildings](https://kenney.nl/assets/modular-buildings) |
| [`shop/`](https://crunchy000.github.io/Training/3d/shop/) | a small shop | Kenney's [Mini Shop](https://kenney.nl/assets/mini-shop) |
| [`v8/`](https://crunchy000.github.io/Training/3d/v8/) | a V8 engine | a model from grab3d.com, split into its pieces |
| [`jet/`](https://crunchy000.github.io/Training/3d/jet/) | a turbofan on a stand | a model from grab3d.com, cut into sections |

All eight are the `looseparts` site template of Lab
(`core/aws/samples/sites/looseparts`), which comes in these eight kinds: the
same pages and scripts, with other words, colours and a model in its tables.
Here the words and files that are in tables there are written into each
page. Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html` | the list of the eight |
| `KIND/index.html` | a page |
| `site.css` | how they all look |
| `models.js` | loads the page's `.glb` file, takes every object of it as a part, and moves the parts with the scroll |
| `motion.js` | how far each section is scrolled (`--p`), and the heading as wide as the page |
| `three.js` | the parts of [three.js](https://threejs.org) that `models.js` uses, as one file (MIT) |
| `KIND.glb`, `KIND.webp` | a model, and its still picture |
| `fonts/bricolage.woff2` | Bricolage Grotesque (SIL Open Font License) |

The kits are by Kenney, and the two engines say in their files that they are
from grab3d.com; all are under Creative Commons Zero.
