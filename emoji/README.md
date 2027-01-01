# A header of tiled emoji

**Live:** <https://crunchy000.github.io/Training/emoji/>

A designer's page whose header is a wallpaper of emoji and words, drawn
live on a canvas. Each does something little now and then, gets out of
the pointer's way and jumps when it is tapped, and the controls under the
headline change the emoji, the pattern, the spacing and the colours, and
switch Google's animations of the emoji on and off. Each page of work
has a wallpaper and a colour theme of its own. For who asks for less motion
the wallpaper stands still, and without the script the page is its words on
the theme's colour.

It is the `playground` site template of Lab
(`core/aws/samples/sites/playground`): the emoji, the words among them and
the theme are fields of a record there. Here they are written into the
pages. Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html` | the front page |
| `work/SLUG/index.html` | a page of work |
| `site.css` | how they look; a theme is a few colours |
| `emoji.js` | draws the wallpaper from the page's `data-emoji` |
| `lottie-canvas.js` | plays Google's [animated emoji](https://googlefonts.github.io/noto-emoji-animation/) (CC BY 4.0), which are fetched from Google's server: [lottie-web](https://github.com/airbnb/lottie-web)'s light canvas build (MIT) |
| `motion.js` | what comes in as it is reached, and where the pointer is |
| `fonts/` | Bagel Fat One and DM Sans (SIL Open Font License) |
