# A globe of dots, with your places on it

**Live:** <https://crunchy000.github.io/Training/globe/>

Two pages whose globe is drawn live: the land as dots, a name on each place,
and lines between them. It turns to each place as the page is scrolled, a
drag turns it by hand, and a name on it goes to that place's words. Without
WebGL the same globe is drawn on a plain canvas, and where nothing can be
drawn, or with no script, the first screen has a still picture of it.

| Page | What it shows |
|---|---|
| [`freight/`](https://crunchy000.github.io/Training/globe/freight/) | the dark theme, and lines from the first place to each of the others |
| [`voyage/`](https://crunchy000.github.io/Training/globe/voyage/) | the paper theme, and a line from each place to the next |

Both are the `meridian` site template of Lab
(`core/aws/samples/sites/meridian`): the places, with where they are, their
words and their pictures, are records of a table there, and the theme and
the lines are fields of another. Here they are written into each page.
Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html` | the list of the two |
| `KIND/index.html` | a page |
| `site.css` | how they look; a theme is four colours |
| `globe.js` | draws the globe (WebGL, and nothing else) and moves the names |
| `globe.webp` | the still picture of the globe, for where it cannot be drawn |
| `check.html`, `check.js` | a page that tries each thing the globe needs and writes what the browser does, for a browser that draws no globe |
| `land.js` | which dots are on land, from [Natural Earth](https://www.naturalearthdata.com) (public domain) |
| `motion.js` | the heading as wide as the page, and what comes in as it is reached |
| `*.jpg` | the places from orbit: astronauts' photographs, from NASA (public domain) |
| `fonts/onest.woff2` | Onest (SIL Open Font License) |
