# A page of animated emoji

**Live:** <https://crunchy000.github.io/Training/liftoff/>

A launch page whose pictures are animations: a rocket that follows the
pointer and hurries when it is clicked, four steps whose animations are
play in turn as the page is scrolled, and cards that play under the pointer. Each is a
[Lottie](https://airbnb.io/lottie/) file. For who asks for less motion each
is one still frame, and without the script each is the emoji itself.

It is the `liftoff` site template of Lab
(`core/aws/samples/sites/liftoff`): every word is a record of a table
there, and each animation is either a Lottie file of a record's or an emoji
typed in a field, which is played from Google's animated set. Here the
words are written into the page. Change it there, and copy it again:

| File | What it is |
|---|---|
| `index.html` | the page |
| `dragon/index.html` | the same page with other words, emoji and colours: a noodle house, whose dragon flies through, with every emoji in shades of gold |
| `site.css` | how it looks; a theme is the ground, the words and four tones |
| `play.js` | fetches each animation and plays it: in view, once, under the pointer, or while its step is on |
| `lottie-canvas.js` | the player, [lottie-web](https://github.com/airbnb/lottie-web)'s light canvas build (MIT) |
| `motion.js` | what comes in as it is reached, and where the pointer is |
| `rocket.json`, `dragon-flies.json` | the rocket and the dragon, two of Google's [animated emoji](https://googlefonts.github.io/noto-emoji-animation/) (CC BY 4.0); the others are fetched from Google's server |
| `fonts/` | Gabarito and Onest (SIL Open Font License) |
