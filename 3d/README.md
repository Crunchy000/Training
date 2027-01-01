# 3D in the page: one template, six models

**Live:** <https://crunchy000.github.io/Training/3d/>

Six pages whose model is drawn live as the page is scrolled, with no video.
Three build themselves and three come apart. Parts get out of the
pointer's way, a drag turns the model, and what has a turning part turns it.
Who asks for less motion, or has no WebGL, sees a still picture and all the
words.

| Page | Model | Made with |
|---|---|---|
| [`house/`](https://crunchy000.github.io/Training/3d/house/) | a brick house | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`lighthouse/`](https://crunchy000.github.io/Training/3d/lighthouse/) | a lighthouse on a rock | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`letters/`](https://crunchy000.github.io/Training/3d/letters/) | the words in the page's `data-write`, laid in bricks by `models.js` | Kenney's [Brick Kit](https://kenney.nl/assets/brick-kit) |
| [`cogs/`](https://crunchy000.github.io/Training/3d/cogs/) | a machine of sixteen turning cogs | Kenney's [Factory Kit](https://kenney.nl/assets/factory-kit) |
| [`moonbase/`](https://crunchy000.github.io/Training/3d/moonbase/) | a moon base | Kenney's [Space Kit](https://kenney.nl/assets/space-kit) |
| [`board/`](https://crunchy000.github.io/Training/3d/board/) | a circuit board: its parts, its solder mask and four layers of copper | the Compute Module 4 IO Board, from the [design files](https://pip.raspberrypi.com/categories/1210-design-files) that Raspberry Pi gives away for any use; `models/board.mjs` of the template draws it, with the small parts from [KiCad's library of 3D models](https://gitlab.com/kicad/libraries/kicad-packages3D) |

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

The kits are by Kenney, under Creative Commons Zero. The circuit board is
Raspberry Pi's, whose [design files](https://www.raspberrypi.com/licensing/)
are free to use, copy, change and pass on for any purpose. Its small parts
are from KiCad's library of 3D models (CC BY-SA 4.0, with an exception that
lets a design which uses them, and what is made from it, go free); its
sockets are shapes drawn for this page, and are no maker's own models.
