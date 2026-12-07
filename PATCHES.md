# Changes from upstream

This is the Asciiverse port of Christopher Davis's Vertex City
(github.com/tweakyourpc/vertex-city), the successor to ASCII City 2: a
walk or flight through a real OpenStreetMap city in a browser, in several
views. Nothing of the JavaScript is shipped: `terminal-vertex-city` is a new
program in Rust (Ratatui, crossterm), built on the engine of the Asciiverse
ASCII City port (theasciiverse/terminal-ascii-city), following Vertex
City's design. MIT License (`LICENSE`), like the original.

## Kept from the original

- Everything ASCII City kept: the Overpass query and presets, the
  projection, heights and materials from tags, the road graph keyed by node
  ids, the signal timing and the sun's position.
- The four views: cityscape, wireframe, ASCII and pixel.
- The wireframe's five colour schemes (tron, matrix, blueprint, amber,
  synth) with their values, and its frontier colour for generated ground
  (`render/palettes.js`).
- The generated substrate round the survey (`world/composite.js`): a
  deterministic city outside the extract, its heights scaled so its 90th
  percentile matches the extract's (clamped 0.12 to 2.2, unscaled under 40
  buildings), every generated building marked as simulated.

## Different in the terminal

- Every view is ray traced from building footprints through a grid, shaded
  in linear light under the real sun, and drawn in terminal characters: the
  cityscape in the best blocks the terminal shows (octants, sextants,
  quadrants, half blocks or braille, `n` to change), the ASCII view by
  matching glyph shapes, the pixel view on 2x2 half-block pixels with a
  grade (contrast, saturation, split toning, vignette, sixteen levels a
  channel).
- The wireframe finds its lines from where each ray lands (wall corners,
  roof and storey lines, roof outlines, ground borders, canopy rims), fades
  them where they would crowd, hides what is behind, and adds a bloom; cars
  are outlined boxes.
- The substrate's streets run on a grid turned to the extract's dominant
  street bearing, 76 m blocks and 16 m streets, out to 1.5 km past the
  survey, thinning with distance.
- Signals stand on masts with an arm over the lanes; signal nodes under
  18 m apart are one junction.
- Passes as in Calm and XaoS: one sample a pixel at a resolution that keeps
  up while moving, then the full resolution and up to eight jittered
  samples, on every core.
- Not ported: building interiors and lifts, pedestrians, the live data
  layers (aircraft, earthquakes, cameras, radio, weather) and the infill of
  simulated buildings inside the extract.
