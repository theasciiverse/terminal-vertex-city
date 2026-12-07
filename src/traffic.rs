//! Cars on the street graph, after upstream's agents: each drives a
//! directed edge in its own lane (on the right), picks a random way on at
//! each node without turning back, keeps its distance from the car in
//! front and stops at the line when its signal is not green. Only the
//! cars round the camera are simulated; one that falls far behind is
//! put back on a street nearby.

use std::collections::HashMap;

use crate::math::Vec3;
use crate::signals::{self, Phase};
use crate::world::{hash2, Road};

pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub ax: f64,
    pub az: f64,
    pub bx: f64,
    pub bz: f64,
    pub len: f64,
    pub width: f64,
    pub oneway: bool,
}

struct Node {
    x: f64,
    z: f64,
    out: Vec<usize>,
    /// Index into the world's signal junctions, for a signalled node.
    signal: Option<usize>,
}

pub struct Car {
    pub edge: usize,
    pub d: f64,
    pub speed: f64,
    pub color: (u8, u8, u8),
    pub length: f64,
    next: Option<usize>,
    seed: u64,
    /// Lane offset to the right of the centre line.
    lane: f64,
}

pub struct Traffic {
    pub edges: Vec<Edge>,
    nodes: Vec<Node>,
    pub cars: Vec<Car>,
    rng: u64,
    /// Edges within reach of the camera, refreshed as it moves.
    near: Vec<usize>,
    near_at: (f64, f64),
}

const CRUISE: f64 = 11.0;
const ACCEL: f64 = 2.5;
const BRAKE: f64 = 6.0;
const GAP: f64 = 3.0;
const RANGE: f64 = 260.0;

const PAINT: [(u8, u8, u8); 10] = [
    (200, 30, 30),
    (230, 230, 225),
    (25, 25, 28),
    (40, 70, 140),
    (150, 150, 155),
    (230, 190, 40),
    (60, 110, 70),
    (110, 30, 40),
    (235, 200, 40),
    (90, 95, 105),
];

impl Traffic {
    pub fn build(roads: &[Road], junctions: &[crate::roadgraph::SignalJunction]) -> Option<Traffic> {
        let mut index: HashMap<(i64, i64, u64), usize> = HashMap::new();
        let mut nodes: Vec<Node> = Vec::new();
        let mut edges = Vec::new();
        let mut node_of = |nodes: &mut Vec<Node>, id: Option<u64>, x: f64, z: f64| {
            let key = match id {
                Some(id) => (0, 0, id),
                None => ((x * 2.0).round() as i64, (z * 2.0).round() as i64, 0),
            };
            *index.entry(key).or_insert_with(|| {
                nodes.push(Node { x, z, out: Vec::new(), signal: None });
                nodes.len() - 1
            })
        };
        for r in roads.iter().filter(|r| r.drivable && !matches!(r.class.as_str(), "service" | "track")) {
            for i in 0..r.pts.len().saturating_sub(1) {
                let (ax, az) = r.pts[i];
                let (bx, bz) = r.pts[i + 1];
                let len = ((bx - ax).powi(2) + (bz - az).powi(2)).sqrt();
                if len < 0.3 {
                    continue;
                }
                let a = node_of(&mut nodes, r.node_ids[i], ax, az);
                let b = node_of(&mut nodes, r.node_ids[i + 1], bx, bz);
                let oneway = r.oneway != 0;
                if r.oneway >= 0 {
                    edges.push(Edge { from: a, to: b, ax, az, bx, bz, len, width: r.width, oneway });
                }
                if r.oneway <= 0 {
                    edges.push(Edge { from: b, to: a, ax: bx, az: bz, bx: ax, bz: az, len, width: r.width, oneway });
                }
            }
        }
        if edges.is_empty() {
            return None;
        }
        for (i, e) in edges.iter().enumerate() {
            nodes[e.from].out.push(i);
        }
        for (ji, j) in junctions.iter().enumerate() {
            for n in nodes.iter_mut() {
                if (n.x - j.x).abs() < 14.0 && (n.z - j.z).abs() < 14.0 && ((n.x - j.x).powi(2) + (n.z - j.z).powi(2)) < 196.0 {
                    n.signal = Some(ji);
                }
            }
        }
        Some(Traffic { edges, nodes, cars: Vec::new(), rng: 0x5eed, near: Vec::new(), near_at: (f64::INFINITY, 0.0) })
    }

    fn rand(&mut self) -> u64 {
        self.rng = hash2(self.rng, 17, 31);
        self.rng
    }

    fn lane_for(e: &Edge) -> f64 {
        if e.oneway {
            0.0
        } else {
            (e.width * 0.25).clamp(1.4, 3.5)
        }
    }

    /// World position and heading of a car.
    pub fn pose(&self, c: &Car) -> (Vec3, Vec3) {
        let e = &self.edges[c.edge];
        let hx = (e.bx - e.ax) / e.len;
        let hz = (e.bz - e.az) / e.len;
        let t = c.d.clamp(0.0, e.len);
        // Right of heading (hx, hz) is (hz, -hx).
        let x = e.ax + hx * t + hz * c.lane;
        let z = e.az + hz * t - hx * c.lane;
        (Vec3::new(x, 0.0, z), Vec3::new(hx, 0.0, hz))
    }

    fn refresh_near(&mut self, cam: Vec3) {
        if (self.near_at.0 - cam.x).abs() < 40.0 && (self.near_at.1 - cam.z).abs() < 40.0 {
            return;
        }
        self.near_at = (cam.x, cam.z);
        let r2 = (RANGE * 0.9).powi(2);
        self.near = (0..self.edges.len())
            .filter(|&i| {
                let e = &self.edges[i];
                let mx = (e.ax + e.bx) * 0.5 - cam.x;
                let mz = (e.az + e.bz) * 0.5 - cam.z;
                mx * mx + mz * mz < r2
            })
            .collect();
    }

    fn spawn(&mut self, cam: Vec3, away_from_view: Option<Vec3>) -> Option<Car> {
        if self.near.is_empty() {
            return None;
        }
        for _ in 0..12 {
            let r = self.rand();
            let ei = self.near[(r % self.near.len() as u64) as usize];
            let e = &self.edges[ei];
            let d = (r >> 20) as f64 % 1000.0 / 1000.0 * e.len;
            let lane = Self::lane_for(e);
            let probe = Car { edge: ei, d, speed: 0.0, color: (0, 0, 0), length: 4.4, next: None, seed: r, lane };
            let (p, _) = self.pose(&probe);
            if let Some(v) = away_from_view {
                // Respawns go out of sight, behind the camera.
                let to = Vec3::new(p.x - cam.x, 0.0, p.z - cam.z);
                if to.dot(v) > 0.0 && to.mag() < 150.0 {
                    continue;
                }
            }
            if self.cars.iter().any(|c| {
                let (q, _) = self.pose(c);
                (q.x - p.x).powi(2) + (q.z - p.z).powi(2) < 64.0
            }) {
                continue;
            }
            let color = PAINT[(r >> 40) as usize % PAINT.len()];
            let length = if (r >> 50) % 9 == 0 { 7.5 } else { 4.2 + ((r >> 44) % 6) as f64 * 0.12 };
            return Some(Car { edge: ei, d, speed: CRUISE * 0.6, color, length, next: None, seed: r, lane });
        }
        None
    }

    fn choose_next(&mut self, c: &Car) -> Option<usize> {
        let e = &self.edges[c.edge];
        let outs: Vec<usize> = self.nodes[e.to].out.iter().copied().filter(|&o| self.edges[o].to != e.from).collect();
        let pool = if outs.is_empty() { self.nodes[e.to].out.clone() } else { outs };
        if pool.is_empty() {
            return None;
        }
        // Mostly straight on: weight each way by how little it turns.
        let (hx, hz) = ((e.bx - e.ax) / e.len, (e.bz - e.az) / e.len);
        let mut best = (pool[0], f64::NEG_INFINITY);
        for &o in &pool {
            let oe = &self.edges[o];
            let dot = ((oe.bx - oe.ax) * hx + (oe.bz - oe.az) * hz) / oe.len;
            let r = (hash2(c.seed, o as i64, self.rng as i64 & 0xffff) % 1000) as f64 / 1000.0;
            let score = dot * 0.8 + r * 1.2;
            if score > best.1 {
                best = (o, score);
            }
        }
        Some(best.0)
    }

    /// Advance by `dt` seconds. `count` cars are kept round `cam`.
    pub fn update(&mut self, dt: f64, cam: Vec3, view: Vec3, now_secs: f64, junctions: &[crate::roadgraph::SignalJunction], count: usize) {
        self.refresh_near(cam);
        // Too far from the camera: put back near it.
        let mut i = 0;
        while i < self.cars.len() {
            let (p, _) = self.pose(&self.cars[i]);
            if (p.x - cam.x).powi(2) + (p.z - cam.z).powi(2) > RANGE * RANGE {
                self.cars.swap_remove(i);
            } else {
                i += 1;
            }
        }
        let first = self.cars.is_empty();
        let mut tries = 0;
        while self.cars.len() < count && tries < 8 {
            tries += 1;
            let v = if first { None } else { Some(view) };
            if let Some(c) = self.spawn(cam, v) {
                self.cars.push(c);
            }
        }

        let poses: Vec<(Vec3, Vec3)> = self.cars.iter().map(|c| self.pose(c)).collect();
        for k in 0..self.cars.len() {
            let (p, h) = poses[k];
            let mut limit = CRUISE * (0.85 + (self.cars[k].seed % 30) as f64 / 100.0);
            // The car in front.
            let mut gap = f64::INFINITY;
            for (j, (q, qh)) in poses.iter().enumerate() {
                if j == k {
                    continue;
                }
                let dx = q.x - p.x;
                let dz = q.z - p.z;
                let ahead = dx * h.x + dz * h.z;
                let side = (dx * h.z - dz * h.x).abs();
                if ahead > 0.0 && ahead < 40.0 && side < 1.6 && qh.dot(h) > 0.3 {
                    gap = gap.min(ahead - (self.cars[j].length + self.cars[k].length) * 0.5);
                }
            }
            // The signal at the end of this edge.
            let e = &self.edges[self.cars[k].edge];
            let mut stop_in = f64::INFINITY;
            if let Some(ji) = self.nodes[e.to].signal {
                let j = &junctions[ji];
                let mut best = (0usize, f64::NEG_INFINITY);
                for (ai, a) in j.approaches.iter().enumerate() {
                    let dot = -(a.dx * h.x + a.dz * h.z);
                    if dot > best.1 {
                        best = (ai, dot);
                    }
                }
                if let Some(a) = j.approaches.get(best.0) {
                    let phase = signals::signal_state(now_secs, a.group, j.offset);
                    let stop_at = e.len - (e.width * 0.5 + 4.0).min(e.len * 0.8);
                    let left = stop_at - self.cars[k].d;
                    let braking = self.cars[k].speed * self.cars[k].speed / (2.0 * BRAKE);
                    // Amber: stop only if there is room to.
                    if phase == Phase::Red && left > -0.5 || phase == Phase::Amber && left > braking {
                        stop_in = left.max(0.0);
                    }
                }
            }
            let room = gap.min(stop_in + 1.0) - GAP;
            if room < 30.0 {
                // Speed that can still stop in the room left.
                limit = limit.min((2.0 * BRAKE * room.max(0.0)).sqrt());
            }
            let c = &mut self.cars[k];
            if c.speed < limit {
                c.speed = (c.speed + ACCEL * dt).min(limit);
            } else {
                c.speed = (c.speed - BRAKE * 1.5 * dt).max(limit).max(0.0);
            }
            c.d += c.speed * dt;
        }
        // Onto the next edge.
        for k in 0..self.cars.len() {
            let mut guard = 0;
            while self.cars[k].d > self.edges[self.cars[k].edge].len && guard < 4 {
                guard += 1;
                let next = match self.cars[k].next.take() {
                    Some(n) => Some(n),
                    None => {
                        let c = &self.cars[k];
                        let probe = Car { edge: c.edge, d: c.d, speed: 0.0, color: c.color, length: c.length, next: None, seed: c.seed, lane: c.lane };
                        self.choose_next(&probe)
                    }
                };
                let Some(n) = next else {
                    self.cars[k].d = self.edges[self.cars[k].edge].len;
                    self.cars[k].speed = 0.0;
                    break;
                };
                let over = self.cars[k].d - self.edges[self.cars[k].edge].len;
                self.cars[k].edge = n;
                self.cars[k].d = over;
                self.cars[k].lane = Self::lane_for(&self.edges[n]);
            }
        }
    }
}
