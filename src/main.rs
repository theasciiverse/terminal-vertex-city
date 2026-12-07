mod app;
mod astro;
mod blit;
mod camera;
mod glyphs;
mod ground;
mod mapview;
mod math;
mod octants;
mod osm;
mod renderer;
mod roadgraph;
mod shade;
mod signals;
mod substrate;
mod trace;
mod traffic;
mod wire;
mod world;

use std::io;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event, KeyboardEnhancementFlags, MouseButton, MouseEventKind, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, ExecutableCommand};
use log::debug;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Terminal;

use app::App;
use blit::Blitter;

const FRAME_TIME: Duration = Duration::from_millis(16);
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(500);

const USAGE: &str = "\
Usage: terminal-vertex-city [options] [city]

city:  manhattan, tokyo, london, paris or demo; procedural; \"lat,lon\";
       or \"south,west,north,east\". Default: Midtown South Manhattan.

  -v, --view NAME       cityscape (the default), wireframe, ascii or pixel
  -r, --renderer NAME   the blocks the cityscape is drawn in: octant,
                        sextant, quadrant, half, braille or ascii; best
                        (the default) picks the best the terminal shows
  -p, --palette NAME    wireframe colours: tron (the default), matrix,
                        blueprint, amber or synth
      --time HOURS      move the sun this many hours from now
      --refresh         fetch the map again instead of using the cache
      --camera X,Y,Z,YAW,PITCH
                        start there (metres from the middle of the map,
                        degrees); above eye height starts flying
  -h, --help            this text
  -V, --version         the version
";

struct Opts {
    city: Option<String>,
    renderer: Option<Blitter>,
    view: Option<renderer::View>,
    palette: usize,
    time: f64,
    refresh: bool,
    camera: Option<Vec<f64>>,
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts { city: None, renderer: None, view: None, palette: 0, time: 0.0, refresh: false, camera: None };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("terminal-vertex-city {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "-r" | "--renderer" => {
                let v = args.next().ok_or("--renderer needs a name")?;
                o.renderer = Some(if v == "best" { blit::best_for_terminal() } else { Blitter::parse(&v).ok_or_else(|| format!("unknown renderer {v:?}"))? });
            }
            "-v" | "--view" => {
                let v = args.next().ok_or("--view needs a name")?;
                o.view = Some(renderer::View::parse(&v).ok_or_else(|| format!("unknown view {v:?}"))?);
            }
            "-p" | "--palette" => {
                let v = args.next().ok_or("--palette needs a name")?;
                o.palette = wire::PALETTES.iter().position(|p| p.name == v).ok_or_else(|| format!("unknown palette {v:?}"))?;
            }
            "--time" => {
                let v = args.next().ok_or("--time needs a number of hours")?;
                o.time = v.parse().map_err(|_| format!("bad --time {v:?}"))?;
            }
            "--refresh" => o.refresh = true,
            "--camera" => {
                let v = args.next().ok_or("--camera needs X,Y,Z,YAW,PITCH")?;
                let n: Vec<f64> = v.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| format!("bad --camera {v:?}"))?;
                if n.len() != 5 {
                    return Err(format!("--camera wants five numbers, got {v:?}"));
                }
                o.camera = Some(n);
            }
            s if s.starts_with('-') && s.parse::<f64>().is_err() => return Err(format!("unknown option {s}")),
            _ => o.city = Some(a),
        }
    }
    Ok(o)
}

fn main() -> io::Result<()> {
    env_logger::init();
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("terminal-vertex-city: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    debug!("terminal-vertex-city starting");
    let city = osm::resolve_city(opts.city.as_deref());

    enable_raw_mode()?;
    io::stdout().execute(EnterAlternateScreen)?;
    execute!(io::stdout(), crossterm::event::EnableMouseCapture)?;
    // Key releases, where the terminal can report them, for smooth walking.
    let releases = crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false);
    if releases {
        let _ = execute!(io::stdout(), PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES | KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
    }
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let result = run(&mut terminal, city, opts, releases);

    if releases {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    execute!(io::stdout(), crossterm::event::DisableMouseCapture)?;
    disable_raw_mode()?;
    io::stdout().execute(LeaveAlternateScreen)?;
    debug!("terminal-vertex-city exiting");
    result
}

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, city: osm::CitySelection, opts: Opts, releases: bool) -> io::Result<()> {
    if let osm::CitySelection::Bbox(_, label) = &city {
        terminal.draw(|f| {
            let area = f.area();
            let msg = Paragraph::new(format!("\n\n\nLoading {label} from OpenStreetMap...\n\n(the first time can take a minute; after that it is kept)"))
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::Rgb(200, 190, 150)));
            f.render_widget(msg, area);
        })?;
    }

    // The cityscape draws in the best blocks the terminal shows unless
    // asked otherwise; `v` steps through the views, `n` through the blocks.
    let blitter = opts.renderer.unwrap_or_else(blit::best_for_terminal);
    let mut app = App::new(1, city, opts.refresh, blitter);
    if let Some(v) = opts.view {
        app.renderer.view = v;
    }
    app.renderer.palette = opts.palette;
    app.releases = releases;
    app.time_shift_h = opts.time;
    if let Some(c) = &opts.camera {
        app.camera.pos = math::Vec3::new(c[0], c[1].max(0.6), c[2]);
        app.camera.yaw = c[3].to_radians();
        app.camera.pitch = c[4].to_radians();
        app.camera.rebuild_basis();
        app.fly = c[1] > camera::EYE_HEIGHT + 0.5;
        app.world.regenerate_near(app.camera.pos);
    }
    debug!("renderer {:?}, key releases {releases}", blitter);
    let mut last_snapshot = Instant::now();
    let mut last = Instant::now();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    let mut map_area = Rect::default();

    while app.running {
        let frame_start = Instant::now();
        let mut input = false;
        while event::poll(Duration::ZERO)? {
            input = true;
            match event::read()? {
                Event::Key(key) => app.on_key(key),
                Event::Mouse(m) => {
                    if app.show_map {
                        if matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
                            let (wx, wz) = mapview::screen_to_world(&app.camera, &app.world, app.map_zoom_m, map_area, m.column, m.row);
                            app.travel_to(wx, wz);
                        }
                    } else {
                        app.on_mouse(m);
                    }
                }
                Event::Resize(..) => app.renderer.reset(),
                _ => {}
            }
        }
        let dt = last.elapsed().as_secs_f64().min(0.1);
        last = Instant::now();
        app.update(dt);
        let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let traffic_on = app.traffic_on;
        if let Some(t) = app.world.traffic.as_mut() {
            let count = if traffic_on { 90 } else { 0 };
            if !traffic_on {
                t.cars.clear();
            }
            t.update(dt, app.camera.pos, app.camera.view, now_secs, &app.world.road_graph.signal_junctions, count);
        }
        let cars_moving = traffic_on && app.world.traffic.as_ref().is_some_and(|t| !t.cars.is_empty());
        let sun_secs = now_secs + app.time_shift_h * 3600.0;
        let busy = input || app.moving() || app.renderer.settling() || app.message.is_some() || cars_moving;
        // A settled picture only needs redrawing for the signals.
        if !busy && last_draw.elapsed() < Duration::from_millis(250) {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        last_draw = Instant::now();
        if app.message.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(3)) {
            app.message = None;
        }

        let sun = astro::sun_direction_at(app.world.lat0, app.world.lon0, sun_secs);
        let light = shade::Light::new(sun);
        terminal.draw(|f| {
            let area = f.area();
            if app.show_map {
                map_area = area;
                mapview::render_map_view(f.buffer_mut(), area, &app.camera, &app.world, now_secs, app.map_zoom_m);
            } else {
                let ov = renderer::Overlay { labels: app.show_labels, minimap: app.show_minimap, now_secs, light: &light };
                let cam = app.camera;
                app.renderer.draw(f.buffer_mut(), area, &cam, &app.world, &ov);
            }
            if area.height > 2 {
                let text = if let Some((m, _)) = &app.message {
                    format!(" {m} ")
                } else if app.show_map {
                    let zoom = match app.map_zoom_m {
                        Some(r) => format!("{r:.0} m round you"),
                        None => "whole city".to_string(),
                    };
                    format!(" Map: {zoom}   [ ] zoom   click to go there   m back ")
                } else {
                    let shift = if app.time_shift_h != 0.0 { format!("  sun {:+}h", app.time_shift_h) } else { String::new() };
                    format!(
                        " {}{}  {}  {}  {:.1} ms   h help ",
                        app.city_name,
                        shift,
                        if app.fly { "flying" } else { "walking" },
                        match app.renderer.view {
                            renderer::View::Cityscape => format!("cityscape {}", app.renderer.blitter.short()),
                            renderer::View::Wireframe => format!("wireframe {} {}", wire::PALETTES[app.renderer.palette].name, app.renderer.wire_blitter.short()),
                            v => v.name().to_string(),
                        },
                        app.renderer.last_ms
                    )
                };
                let w = text.chars().count().min(area.width as usize) as u16;
                let bar = Rect { x: area.x, y: area.y + area.height - 1, width: w, height: 1 };
                f.render_widget(Paragraph::new(text).style(Style::default().fg(Color::Rgb(215, 215, 200)).bg(Color::Rgb(14, 16, 22))), bar);
            }
            if app.show_help {
                draw_help(f, area);
            }
        })?;

        if last_snapshot.elapsed() >= SNAPSHOT_INTERVAL {
            debug!(
                "snapshot: pos=({:.1},{:.1},{:.1}) yaw={:.2} pitch={:.2} render={:.1}ms samples={} view={:?} renderer={:?} map={} fly={} cars={}",
                app.camera.pos.x,
                app.camera.pos.y,
                app.camera.pos.z,
                app.camera.yaw,
                app.camera.pitch,
                app.renderer.last_ms,
                app.renderer.samples(),
                app.renderer.view,
                app.renderer.active_blitter(),
                app.show_map,
                app.fly,
                app.world.traffic.as_ref().map_or(0, |t| t.cars.len())
            );
            last_snapshot = Instant::now();
        }
        let elapsed = frame_start.elapsed();
        if elapsed < FRAME_TIME {
            std::thread::sleep(FRAME_TIME - elapsed);
        }
    }
    Ok(())
}

fn draw_help(f: &mut ratatui::Frame, area: Rect) {
    let lines = [
        ("W A S D, arrows", "walk (Shift: run)"),
        ("J L", "turn"),
        ("I K, Home End", "look up and down"),
        ("drag, wheel", "look round, push forward"),
        ("Space", "stop"),
        ("f", "fly or walk"),
        ("e c, PgUp PgDn", "rise and sink when flying"),
        ("v", "next view: cityscape, wireframe, ascii, pixel"),
        ("n", "next blocks (cityscape, wireframe)"),
        ("p", "wireframe colours"),
        ("t", "street and building names"),
        ("x", "traffic on or off"),
        ("o", "minimap"),
        ("m", "map (click to go there)"),
        (", .", "sun an hour back, forward"),
        ("0", "sun now"),
        ("h", "this help"),
        ("q, Esc", "quit"),
    ];
    let w = 66u16.min(area.width);
    let h = (lines.len() as u16 + 4).min(area.height);
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h };
    let text: Vec<Line> = lines.iter().map(|(k, v)| Line::from(format!(" {k:<17} {v}"))).collect();
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(text)
            .block(Block::default().borders(Borders::ALL).title(" terminal-vertex-city "))
            .style(Style::default().fg(Color::Rgb(220, 215, 190)).bg(Color::Rgb(12, 14, 20))),
        r,
    );
}
