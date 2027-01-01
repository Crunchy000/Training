# 3D in the page: one template, ten models

**Live:** <https://crunchy000.github.io/Training/3d/>

Ten pages whose model is drawn live as the page is scrolled, with no video.
Some build themselves and the others come apart. Parts get out of the
pointer's way, a drag turns the model, and what has a turning part turns it.
Who asks for less motion, or has no WebGL, sees a still picture and all the
words.

| Page | Model | Made with |
|---|---|---|
| [`house/`](https://crunchy000.github.io/Training/3d/house/) | a brick house | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`lighthouse/`](https://crunchy000.github.io/Training/3d/lighthouse/) | a lighthouse on a rock | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`bridge/`](https://crunchy000.github.io/Training/3d/bridge/) | a bridge of three arches | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`letters/`](https://crunchy000.github.io/Training/3d/letters/) | the words in the page's `data-write`, laid in bricks by `models.js` | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`cogs/`](https://crunchy000.github.io/Training/3d/cogs/) | a machine of sixteen turning cogs | Kenney's [Factory Kit](https://kenney.nl/assets/factory-kit) |
| [`gears/`](https://crunchy000.github.io/Training/3d/gears/) | the same machine, on a dark page | Kenney's [Factory Kit](https://kenney.nl/assets/factory-kit) |
| [`moonbase/`](https://crunchy000.github.io/Training/3d/moonbase/) | a moon base | Kenney's [Space Kit](https://kenney.nl/assets/space-kit) |
| [`flat/`](https://crunchy000.github.io/Training/3d/flat/) | a furnished flat | Kenney's [Furniture Kit](https://kenney.nl/assets/furniture-kit) |
| [`works/`](https://crunchy000.github.io/Training/3d/works/) | a factory line | Kenney's [Factory Kit](https://kenney.nl/assets/factory-kit) |
| [`shop/`](https://crunchy000.github.io/Training/3d/shop/) | a small shop | Kenney's [Mini Shop](https://kenney.nl/assets/mini-shop) |

All of them are the `looseparts` site template of Lab
(`core/aws/samples/sites/looseparts`), which comes in these kinds: the same
pages and scripts, with other words, colours and a model in its tables. Here
the words and files that are in tables there are written into each page.
Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html` | the list of them |
| `KIND/index.html` | a page |
| `site.css` | how they all look |
| `models.js` | loads the page's `.glb` file, takes every object of it as a part, and moves the parts with the scroll |
| `motion.js` | how far each section is scrolled (`--p`), and the heading as wide as the page |
| `three.js` | the parts of [three.js](https://threejs.org) that `models.js` uses, as one file (MIT) |
| `*.glb`, `*.webp` | a model, and its still picture |
| `fonts/bricolage.woff2` | Bricolage Grotesque (SIL Open Font License) |

The kits are by Kenney, under Creative Commons Zero.
