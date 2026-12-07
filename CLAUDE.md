# terminal-vertex-city

A terminal port of [Vertex City](https://github.com/tweakyourpc/vertex-city) by
tweakyourpc (Christopher Davis, MIT), the successor to ASCII City 2: walk or fly
a real OpenStreetMap city, standing on a generated city that carries on past
the edge of the map, in four views. Rust, Ratatui, crossterm. Kind `art`
(Art & Demos), next to XaoS and Calm: it draws for its own sake.

Built 2026-12-07 on the engine of `../terminal-ascii-city` (copied, then
extended: the two share most files and fixes go to both by hand). What this
one adds is listed below; everything else (ray tracer, ground raster, shading,
passes, blitters, traffic, OSM loading) is described in that project's
CLAUDE.md.

## Running

```bash
cargo run --release                         # Midtown South Manhattan
cargo run --release -- tokyo -v wireframe   # a preset, in the wireframe
cargo run --release -- 59.33,18.06 -v pixel -p amber
cargo run --release -- procedural           # no network at all
RUST_LOG=debug cargo run --release 2>vc.log # session log
```

`-h` lists every option: `-v/--view`, `-r/--renderer` (the blocks of the
cityscape), `-p/--palette`, `--time HOURS`, `--refresh`,
`--camera X,Y,Z,YAW,PITCH` (for screenshots). Extracts are cached in
`~/.cache/terminal-vertex-city/` (`%LOCALAPPDATA%` on Windows).

## Controls

| Key | Action |
|---|---|
| W A S D, arrows | walk (Shift runs; velocity with inertia, slides along walls) |
| J L | turn; I K, Home End: look up and down |
| drag, wheel | look round; push forward |
| f | fly or walk; E C, PgUp PgDn rise and sink |
| v | next view: cityscape, wireframe, ascii, pixel |
| n | next blocks for the cityscape or the wireframe |
| p | wireframe colours (tron, matrix, blueprint, amber, synth) |
| t / o / x / m | names, minimap, traffic, map (`[` `]` zoom, click to go) |
| `,` `.` / 0 | sun an hour back or forward / sun now |
| h | help; q or Esc quits |

## The four views (`renderer::View`)

- **Cityscape**: the lit, shaded city in the best blocks the terminal shows
  (`blit::best_for_terminal`: octants in ghostty, kitty, wezterm and foot,
  half blocks under tmux or screen, ASCII on the Linux console, sextants
  elsewhere); `n` steps through octant, sextant, quadrant, half, braille and
  ASCII.
- **Wireframe** (`wire.rs`): the same traced rays, but each surface is a face
  just off the void and only its outline lights up, so hidden lines stay
  hidden. Outlines are found analytically from the hit and the pixel's world
  footprint: wall corners (edge ends along the ring), roof and ground lines,
  storey lines that fade out where they would crowd, roof outlines (edge
  distance), ground material borders (water, green, roadway against the
  rest), canopy rims and equators. Lines fade by how far apart they land on
  screen (`density`), so a distant block reads as a shape instead of a solid
  glow, and with distance into the void. A two-pass box-blur bloom adds the
  phosphor glow. Cars are depth-tested box outlines, poles and lamps take the
  ground colour, signals keep their real colours. Upstream's five palettes
  (`render/palettes.js`), linear values as given; generated buildings and
  streets are drawn in the frontier colour, so the edge of the survey shows.
  Braille by default (`n` cycles the rest, never ASCII); flat braille cells
  are left plain, not dithered (`blit(.., dither = false, ..)`).
- **ASCII**: the shaded city in AAlib-style shape-matched ASCII (the same
  blitter ASCII City defaults to). Sky cells are a plain gradient with stars
  kept as `.` and `+`, as upstream draws its sky; flat cells get sparser,
  quieter glyphs.
- **Pixel**: the shaded city on 2x2 chunky pixels in half blocks, with a grade:
  more contrast and saturation, teal shadows, warm highlights, a vignette, and
  sixteen levels a channel. (Ordered dithering per channel was tried and made
  colour noise in the sky.)

## The generated substrate (`substrate.rs`)

After upstream's `world/composite.js`: the surveyed extract stands in a
deterministic generated city, so the skyline does not stop a few hundred
metres away. Its street grid is turned to the extract's dominant street
bearing (a length-weighted, smoothed histogram of segment angles folded into
0..90 degrees), blocks are 76 m with 16 m streets, every block clear of the
surveyed rectangle (8 m margin) and within 1.5 km of it gets one to four
buildings or a park, and the city thins out with distance. Heights are scaled
so the substrate's 90th percentile matches the extract's (clamped 0.12 to 2.2,
1 if fewer than 40 buildings), as upstream's `heightScaleFor`. Every generated
building has `simulated = true`. The ground raster still covers only the
extract; outside it `substrate::ground_at` and `lamp_at` give the generated
streets and their lamp light. Midtown Manhattan: 4,411 generated buildings
round 1,933 surveyed, heights x0.89.

## Also new here

- Signals on mast arms: a mast on the corner to the right of oncoming traffic,
  an arm over the lanes with the head hung from it, and a low second head.
- Poles are clipped to a near plane before projecting (an end just in front
  of the eye smeared a line across the screen); fixed in ASCII City too.

## Not ported (yet)

Upstream's building interiors and lifts, pedestrians, the live layers
(aircraft, earthquakes, ALPR, radio, weather), planets, and its infill of
simulated buildings in gaps inside the extract.

## Checking it

Screenshots come from tmux: run in a detached session, `capture-pane -e -N -p`
(`-N` keeps trailing spaces, without it trailing sky cells come out black),
then render the ANSI to PNG. tmux 3.6 counts some Unicode 16 octants and
sextants as double width and shifts rows, so captures use `-r half` or the
braille wireframe; real terminals are fine.

Measured at 160x50 here (24 threads): cityscape 1 to 4 ms a frame still and
moving in half blocks, wireframe 2 to 9 ms, a night street view about 20 ms
while it settles.

## Release and catalog

In the catalog as `terminal-vertex-city` (kind `art`, `hub/catalog/terminal-vertex-city.toml` and
`.md`, preview in `hub/site/casts/`). `.github/workflows/release.yml`
builds six targets on a `*-av.*` tag (static musl Linux in Alpine, macOS,
Windows MSVC) into a GitHub release with SHA256SUMS; first tag v0.1.0-av.1.
Local static build as the workflow does it:
`docker run --rm -v "$PWD":/src -w /src -e CARGO_TARGET_DIR=/src/target-musl rust:1-alpine sh -c 'apk add musl-dev && cargo build --release --locked'`.
Preview: `asciiverse/record-preview.sh target-musl/release/terminal-vertex-city asciiverse/terminal-vertex-city.cast`
(100x30, 28 s, 20 fps; uses the cached Manhattan extract), then copy the cast
to `hub/site/casts/`.
