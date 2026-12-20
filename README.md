<p align="center"><a href="https://asciiverse.sh"><img src="https://asciiverse.sh/img/logo.png" alt="Asciiverse: where text comes alive" width="396"></a></p>

> Part of [Asciiverse](https://asciiverse.sh), a free collection of over 400 terminal games and programs, old and new, installed and launched by one small client, [av](https://asciiverse.sh/get-av.html). To run this one: `av install terminal-vertex-city`

# terminal-vertex-city

Walk or fly a real city from OpenStreetMap in your terminal. The map's
buildings stand in a generated city that carries on past the edge of the
survey, under the real sun for that place and hour, with traffic that keeps
its lanes and stops at the lights. Four ways to see it: a lit cityscape in
block characters, a glowing wireframe, ASCII art, and chunky graded pixels.

```
terminal-vertex-city                  # Midtown South Manhattan
terminal-vertex-city tokyo -v wire    # manhattan, tokyo, london, paris, demo
terminal-vertex-city 59.33,18.06      # anywhere, by latitude and longitude
terminal-vertex-city procedural       # an endless invented city
```

`v` changes the view, `n` the block characters, `p` the wireframe colours,
`f` flies, `m` opens the map, `h` shows every key.

## Credits

A terminal port of [Vertex City](https://github.com/tweakyourpc/vertex-city)
by Christopher Davis (tweakyourpc), MIT. The wireframe colour schemes, the
generated substrate round the survey and the traffic signal timing follow it.
Map data © OpenStreetMap contributors, ODbL, fetched through the Overpass API.
The ASCII glyph shapes are measured from DejaVu Sans Mono.

## Licence

MIT.
