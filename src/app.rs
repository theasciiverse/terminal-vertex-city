use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use log::{debug, warn};

use crate::blit::Blitter;
use crate::camera::{Camera, EYE_HEIGHT};
use crate::math::Vec3;
use crate::osm;
use crate::renderer::Renderer;
use crate::world::World;

const WALK_SPEED: f64 = 5.0;
const FAST: f64 = 5.0;
const TURN_SPEED: f64 = 1.7;
const LOOK_SPEED: f64 = 1.1;
const PITCH_LIMIT: f64 = 1.45;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Act {
    Forward,
    Back,
    Left,
    Right,
    TurnLeft,
    TurnRight,
    LookUp,
    LookDown,
    Rise,
    Sink,
}

pub struct App {
    pub camera: Camera,
    pub world: World,
    pub renderer: Renderer,
    pub running: bool,
    pub show_labels: bool,
    pub show_minimap: bool,
    pub show_help: bool,
    pub show_map: bool,
    pub map_zoom_m: Option<f64>,
    pub fly: bool,
    pub traffic_on: bool,
    pub city_name: String,
    /// Hours added to the real clock for the sun (`,` and `.`).
    pub time_shift_h: f64,
    /// Key-release events arrive (Kitty keyboard protocol).
    pub releases: bool,
    held: HashMap<Act, (Instant, bool)>,
    fast: bool,
    vel: Vec3,
    drag: Option<(u16, u16)>,
    pub message: Option<(String, Instant)>,
}

/// Moves into a wall slide along it rather than stopping dead.
fn try_move(world: &World, pos: Vec3, delta: Vec3) -> Vec3 {
    let r = crate::world::PLAYER_RADIUS;
    let full = pos + delta;
    if !world.point_in_building(full.x, full.z, r) {
        return full;
    }
    let xs = Vec3::new(pos.x + delta.x, pos.y, pos.z);
    if !world.point_in_building(xs.x, xs.z, r) {
        return xs;
    }
    let zs = Vec3::new(pos.x, pos.y, pos.z + delta.z);
    if !world.point_in_building(zs.x, zs.z, r) {
        return zs;
    }
    pos
}

impl App {
    pub fn new(seed: u64, city: osm::CitySelection, refresh: bool, blitter: Blitter) -> Self {
        let (world, name) = match city {
            osm::CitySelection::Procedural => (World::new(seed), "Procedural city".to_string()),
            osm::CitySelection::Bbox(bbox, label) => match osm::load_city(bbox, refresh) {
                Ok(c) if !c.buildings.is_empty() => {
                    debug!("osm: loaded {} buildings for {label}", c.buildings.len());
                    (World::from_osm(c.buildings, c.roads, c.lamps, c.green_areas, c.trees, c.places, c.road_graph, c.lat0, c.lon0), label)
                }
                Ok(_) => {
                    warn!("osm: {label} has no buildings, using the procedural city");
                    (World::new(seed), format!("Procedural city ({label} was empty)"))
                }
                Err(e) => {
                    warn!("osm: could not load {label} ({e}), using the procedural city");
                    (World::new(seed), "Procedural city (no map data)".to_string())
                }
            },
        };
        let spawn = if world.procedural { Vec3::new(0.0, EYE_HEIGHT, 0.0) } else { osm::find_open_spawn(&world) };
        let yaw = if world.procedural { 0.0 } else { best_view_yaw(&world, spawn) };
        let camera = Camera::new(spawn, yaw, 0.08, 2.0);
        debug!("world ready: procedural={} buildings={} spawn=({:.1},{:.1}) yaw={yaw:.2}", world.procedural, world.buildings.len(), spawn.x, spawn.z);
        App {
            camera,
            world,
            renderer: Renderer::new(blitter),
            running: true,
            show_labels: false,
            show_minimap: true,
            show_help: false,
            show_map: false,
            map_zoom_m: None,
            fly: false,
            traffic_on: true,
            city_name: name,
            time_shift_h: 0.0,
            releases: false,
            held: HashMap::new(),
            fast: false,
            vel: Vec3::default(),
            drag: None,
            message: None,
        }
    }

    pub fn say(&mut self, s: impl Into<String>) {
        let s = s.into();
        debug!("message: {s}");
        self.message = Some((s, Instant::now()));
    }

    pub fn travel_to(&mut self, world_x: f64, world_z: f64) {
        if self.world.point_in_building(world_x, world_z, crate::world::PLAYER_RADIUS) {
            debug!("travel_to: ({world_x:.1},{world_z:.1}) is inside a building, ignoring click");
            self.say("That spot is inside a building");
            return;
        }
        self.camera.pos.x = world_x;
        self.camera.pos.z = world_z;
        self.show_map = false;
        self.vel = Vec3::default();
        self.world.regenerate_near(self.camera.pos);
        debug!("travelled to ({world_x:.1},{world_z:.1})");
    }

    /// True while anything moves the camera.
    pub fn moving(&self) -> bool {
        !self.held.is_empty() || self.vel.mag2() > 1e-4
    }

    fn act_of(code: KeyCode) -> Option<Act> {
        Some(match code {
            KeyCode::Char('w') | KeyCode::Char('W') | KeyCode::Up => Act::Forward,
            KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Down => Act::Back,
            KeyCode::Char('a') | KeyCode::Char('A') => Act::Left,
            KeyCode::Char('d') | KeyCode::Char('D') => Act::Right,
            KeyCode::Char('j') | KeyCode::Char('J') | KeyCode::Left => Act::TurnLeft,
            KeyCode::Char('l') | KeyCode::Char('L') | KeyCode::Right => Act::TurnRight,
            KeyCode::Char('i') | KeyCode::Char('I') | KeyCode::Home => Act::LookUp,
            KeyCode::Char('k') | KeyCode::Char('K') | KeyCode::End => Act::LookDown,
            KeyCode::Char('e') | KeyCode::Char('E') | KeyCode::PageUp => Act::Rise,
            KeyCode::Char('c') | KeyCode::Char('C') | KeyCode::PageDown => Act::Sink,
            _ => return None,
        })
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        debug!("key event: {:?} {:?} {:?}", key.code, key.kind, key.modifiers);
        let now = Instant::now();
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
            self.running = false;
            return;
        }
        if let Some(act) = Self::act_of(key.code) {
            let shift = key.modifiers.contains(KeyModifiers::SHIFT) || matches!(key.code, KeyCode::Char(c) if c.is_ascii_uppercase());
            match key.kind {
                KeyEventKind::Release => {
                    self.held.remove(&act);
                }
                KeyEventKind::Press | KeyEventKind::Repeat => {
                    self.fast = shift;
                    if self.releases {
                        self.held.insert(act, (now + Duration::from_secs(3600), true));
                    } else {
                        // Without release events a key counts as held for a
                        // moment after each press or repeat; the first press
                        // covers the keyboard's delay before repeating.
                        let hold = if self.held.contains_key(&act) { 0.12 } else { 0.32 };
                        self.held.insert(act, (now + Duration::from_secs_f64(hold), false));
                    }
                }
            }
            return;
        }
        if key.kind == KeyEventKind::Release {
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                } else {
                    debug!("quit requested");
                    self.running = false;
                }
            }
            KeyCode::Char('h') | KeyCode::Char('?') | KeyCode::F(1) => self.show_help = !self.show_help,
            KeyCode::Char('v') => {
                self.renderer.view = self.renderer.view.next();
                let v = self.renderer.view;
                debug!("view -> {v:?}");
                self.say(format!("View: {}", v.name()));
            }
            KeyCode::Char('n') => match self.renderer.next_blitter() {
                Some(b) => {
                    debug!("blitter -> {b:?}");
                    self.say(format!("Blocks: {}", b.name()));
                }
                None => self.say(format!("The {} view has its own characters", self.renderer.view.name())),
            },
            KeyCode::Char('p') => {
                if self.renderer.view != crate::renderer::View::Wireframe {
                    self.renderer.view = crate::renderer::View::Wireframe;
                } else {
                    self.renderer.palette = (self.renderer.palette + 1) % crate::wire::PALETTES.len();
                }
                let name = crate::wire::PALETTES[self.renderer.palette].name;
                debug!("palette -> {name}");
                self.say(format!("Wireframe colours: {name}"));
            }
            KeyCode::Char('t') => {
                self.show_labels = !self.show_labels;
                self.say(if self.show_labels { "Names on" } else { "Names off" });
            }
            KeyCode::Char('o') => self.show_minimap = !self.show_minimap,
            KeyCode::Char('x') => {
                self.traffic_on = !self.traffic_on;
                self.say(if self.traffic_on { "Traffic on" } else { "Traffic off" });
            }
            KeyCode::Char('m') => {
                self.show_map = !self.show_map;
                debug!("map overview toggled: {}", self.show_map);
            }
            KeyCode::Char('f') => {
                self.fly = !self.fly;
                if !self.fly {
                    self.camera.pos.y = EYE_HEIGHT;
                    if self.world.point_in_building(self.camera.pos.x, self.camera.pos.z, crate::world::PLAYER_RADIUS) {
                        let spot = osm::find_open_spawn_near(&self.world, self.camera.pos);
                        self.camera.pos = spot;
                    }
                }
                self.say(if self.fly { "Flying: e and c (or Page Up and Down) rise and sink" } else { "Walking" });
            }
            KeyCode::Char(' ') => {
                self.vel = Vec3::default();
                self.held.clear();
            }
            KeyCode::Char(',') | KeyCode::Char('<') => self.shift_time(-1.0),
            KeyCode::Char('.') | KeyCode::Char('>') => self.shift_time(1.0),
            KeyCode::Char('0') => {
                self.time_shift_h = 0.0;
                self.say("Time: now");
            }
            KeyCode::Char(']') => {
                self.map_zoom_m = Some((self.map_zoom_m.unwrap_or(240.0) * 0.6).max(15.0));
            }
            KeyCode::Char('[') => {
                self.map_zoom_m = self.map_zoom_m.and_then(|r| {
                    let next = r / 0.6;
                    (next < 3000.0).then_some(next)
                });
            }
            _ => {}
        }
    }

    fn shift_time(&mut self, h: f64) {
        self.time_shift_h += h;
        let s = self.time_shift_h;
        self.say(if s == 0.0 { "Time: now".to_string() } else { format!("Time: {}{} h from now (0 for now)", if s > 0.0 { "+" } else { "" }, s) });
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.drag = Some((m.column, m.row)),
            MouseEventKind::Up(_) => self.drag = None,
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some((x, y)) = self.drag {
                    let dx = m.column as f64 - x as f64;
                    let dy = m.row as f64 - y as f64;
                    self.camera.yaw -= dx * 0.025;
                    self.camera.pitch = (self.camera.pitch - dy * 0.05).clamp(-PITCH_LIMIT, PITCH_LIMIT);
                    self.camera.rebuild_basis();
                }
                self.drag = Some((m.column, m.row));
            }
            MouseEventKind::ScrollUp => {
                let f = self.forward();
                self.vel = self.vel + f * 4.0;
            }
            MouseEventKind::ScrollDown => {
                let f = self.forward();
                self.vel = self.vel - f * 4.0;
            }
            _ => {}
        }
    }

    fn forward(&self) -> Vec3 {
        if self.fly {
            self.camera.view
        } else {
            Vec3::new(self.camera.yaw.cos(), 0.0, self.camera.yaw.sin())
        }
    }

    /// Advance movement by `dt` seconds.
    pub fn update(&mut self, dt: f64) {
        let now = Instant::now();
        self.held.retain(|_, (until, _)| *until > now);
        let on = |a: Act| self.held.contains_key(&a);
        let fast = if self.fast { FAST } else { 1.0 };
        let fly_k = if self.fly { 4.0 } else { 1.0 };

        let turn = (on(Act::TurnLeft) as i32 - on(Act::TurnRight) as i32) as f64;
        let look = (on(Act::LookUp) as i32 - on(Act::LookDown) as i32) as f64;
        if turn != 0.0 || look != 0.0 {
            self.camera.yaw += turn * TURN_SPEED * dt * if self.fast { 2.0 } else { 1.0 };
            self.camera.pitch = (self.camera.pitch + look * LOOK_SPEED * dt).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.camera.rebuild_basis();
        }

        let fwd = self.forward();
        let right = Vec3::new(self.camera.right.x, 0.0, self.camera.right.z).normalize();
        let mut want = Vec3::default();
        if on(Act::Forward) {
            want = want + fwd;
        }
        if on(Act::Back) {
            want = want - fwd;
        }
        if on(Act::Right) {
            want = want + right;
        }
        if on(Act::Left) {
            want = want - right;
        }
        if self.fly {
            if on(Act::Rise) {
                want = want + Vec3::new(0.0, 1.0, 0.0);
            }
            if on(Act::Sink) {
                want = want - Vec3::new(0.0, 1.0, 0.0);
            }
        }
        let speed = WALK_SPEED * fast * fly_k;
        if want.mag2() > 0.0 {
            let target = want.normalize() * speed;
            let k = (dt * 8.0).min(1.0);
            self.vel = self.vel + (target - self.vel) * k;
        } else {
            // Glide to a stop.
            self.vel = self.vel * (-dt * 4.0).exp();
            if self.vel.mag2() < 1e-4 {
                self.vel = Vec3::default();
            }
        }
        if self.vel.mag2() > 0.0 {
            let delta = self.vel * dt;
            if self.fly {
                let mut p = self.camera.pos + delta;
                p.y = p.y.clamp(0.6, 2500.0);
                self.camera.pos = p;
            } else {
                let flat = Vec3::new(delta.x, 0.0, delta.z);
                self.camera.pos = try_move(&self.world, self.camera.pos, flat);
                self.camera.pos.y = EYE_HEIGHT;
            }
            self.world.regenerate_near(self.camera.pos);
        }
    }
}

/// Look down the longest open line from the spawn point, so the first
/// view is along a street rather than at a wall.
fn best_view_yaw(world: &World, p: Vec3) -> f64 {
    let mut best = (0.0, 0.0);
    for i in 0..72 {
        let yaw = i as f64 / 72.0 * std::f64::consts::TAU;
        let d = Vec3::new(yaw.cos(), 0.0, yaw.sin());
        let t = crate::trace::trace(world, p, d, 2000.0).map(|h| h.t).unwrap_or(2000.0);
        if t > best.1 {
            best = (yaw, t);
        }
    }
    best.0
}
