use std::collections::HashMap;

use crate::world::Road;

/// Directed road graph, port of `world/roadgraph.js::buildRoadGraph`. Junction
/// connectivity comes from shared OSM node ids (not geometric coincidence),
/// same reasoning upstream documents: two ways crossing at different nodes
/// may be a bridge/tunnel and must not become a junction.
///
/// Scoped down from the original for this phase: no `positionOnEdge` (that's
/// for routing vehicles along edges, and there are no moving vehicles yet, 
/// `src/agents.js` is still unread, see CLAUDE.md), and junction "arms" are
/// deduplicated by target node only, not by street name, the original also
/// dedups by name (`nodeId:nameId`) so a labelled junction doesn't show two
/// heads for one visually-continuous road; without name/label rendering
/// there's nothing that distinction is protecting yet.
pub struct Node {
    pub x: f64,
    pub z: f64,
    pub signal: bool,
}

pub struct Approach {
    pub dx: f64,
    pub dz: f64,
    pub group: u8,
}

pub struct SignalJunction {
    pub x: f64,
    pub z: f64,
    /// Stable per-junction phase offset so junctions don't blink in unison, 
    /// same reasoning as `trafficlights.js`'s `jn.id * 0.17`.
    pub offset: f64,
    pub approaches: Vec<Approach>,
}

pub struct RoadGraph {
    /// Kept even though nothing reads it yet: it's already computed as part
    /// of building `signal_junctions` (the edges/approaches are derived from
    /// it), and future vehicle routing will need it, cheaper to keep than to
    /// re-derive later.
    #[allow(dead_code)]
    pub nodes: Vec<Node>,
    pub signal_junctions: Vec<SignalJunction>,
}

const NON_DRIVABLE: &[&str] = &[
    "bridleway", "construction", "corridor", "cycleway", "elevator", "footway",
    "path", "pedestrian", "platform", "proposed", "raceway", "steps", "track",
];

/// Node identity key: a real OSM node id when we have one, else a quantized
/// position, same fallback `roadgraph.js::nodeKey` uses for geometry without
/// retained node ids.
#[derive(PartialEq, Eq, Hash, Clone)]
enum NodeKey {
    Osm(u64),
    Pos(i64, i64),
}

fn node_key(node_id: Option<u64>, x: f64, z: f64) -> NodeKey {
    match node_id {
        Some(id) => NodeKey::Osm(id),
        None => NodeKey::Pos((x * 1000.0).round() as i64, (z * 1000.0).round() as i64),
    }
}

struct EdgeEnd {
    from: usize,
    to: usize,
    dx: f64,
    dz: f64,
}

/// A signal is placed at an OSM node id in `signal_node_ids`, or (fallback,
/// for geometry without retained node ids) within 0.75m of a raw signal
/// point, same threshold `roadgraph.js::signalNear` uses.
pub fn build(roads: &[Road], signal_node_ids: &[u64], signal_points: &[(f64, f64)]) -> RoadGraph {
    let mut nodes: Vec<Node> = Vec::new();
    let mut by_key: HashMap<NodeKey, usize> = HashMap::new();
    let mut edges: Vec<EdgeEnd> = Vec::new();
    // outgoing/incoming edge indices per node, built alongside `edges`.
    let mut outgoing: Vec<Vec<usize>> = Vec::new();
    let mut incoming: Vec<Vec<usize>> = Vec::new();

    for road in roads {
        if !road.drivable || road.pts.len() < 2 {
            continue;
        }
        let mut ids: Vec<usize> = Vec::with_capacity(road.pts.len());
        for (&(x, z), &nid) in road.pts.iter().zip(road.node_ids.iter()) {
            let key = node_key(nid, x, z);
            let idx = if let Some(&idx) = by_key.get(&key) {
                idx
            } else {
                let signal = nid.map(|id| signal_node_ids.contains(&id)).unwrap_or(false)
                    || signal_points.iter().any(|&(sx, sz)| {
                        let dx = sx - x;
                        let dz = sz - z;
                        dx * dx + dz * dz <= 0.75 * 0.75
                    });
                let idx = nodes.len();
                nodes.push(Node { x, z, signal });
                outgoing.push(Vec::new());
                incoming.push(Vec::new());
                by_key.insert(key, idx);
                idx
            };
            ids.push(idx);
        }

        for i in 1..road.pts.len() {
            let (ax, az) = road.pts[i - 1];
            let (bx, bz) = road.pts[i];
            let dx = bx - ax;
            let dz = bz - az;
            let len = (dx * dx + dz * dz).sqrt();
            if len < 1e-6 {
                continue;
            }
            let (ux, uz) = (dx / len, dz / len);

            if road.oneway >= 0 {
                let id = edges.len();
                edges.push(EdgeEnd { from: ids[i - 1], to: ids[i], dx: ux, dz: uz });
                outgoing[ids[i - 1]].push(id);
                incoming[ids[i]].push(id);
            }
            if road.oneway <= 0 {
                let id = edges.len();
                edges.push(EdgeEnd { from: ids[i], to: ids[i - 1], dx: -ux, dz: -uz });
                outgoing[ids[i]].push(id);
                incoming[ids[i - 1]].push(id);
            }
        }
    }

    let mut signal_junctions = Vec::new();
    for (node_idx, node) in nodes.iter().enumerate() {
        if !node.signal {
            continue;
        }
        // One approach per distinct neighbour, direction pointing away from
        // this junction along the road (matches `roadgraph.js`'s arms map,
        // minus the name-based dedup, see the module doc comment).
        let mut approaches: Vec<Approach> = Vec::new();
        let mut seen_targets: Vec<usize> = Vec::new();
        for &e in &outgoing[node_idx] {
            let edge = &edges[e];
            if seen_targets.contains(&edge.to) {
                continue;
            }
            seen_targets.push(edge.to);
            approaches.push(Approach { dx: edge.dx, dz: edge.dz, group: 0 });
        }
        for &e in &incoming[node_idx] {
            let edge = &edges[e];
            if seen_targets.contains(&edge.from) {
                continue;
            }
            seen_targets.push(edge.from);
            // Incoming edge direction points *into* this node; the approach
            // direction (away from the junction, toward where traffic comes
            // from) is the reverse.
            approaches.push(Approach { dx: -edge.dx, dz: -edge.dz, group: 0 });
        }

        if approaches.len() < 2 {
            continue;
        }

        // Alternate signal groups from the approach bearings, same as
        // `roadgraph.js::assignGroups`: within ~45 degrees of the first
        // approach (or its reverse) is group 0, everything else is group 1.
        let (rx, rz) = (approaches[0].dx, approaches[0].dz);
        for a in &mut approaches {
            let dot = rx * a.dx + rz * a.dz;
            a.group = if dot.abs() >= std::f64::consts::FRAC_1_SQRT_2 { 0 } else { 1 };
        }

        signal_junctions.push(SignalJunction {
            x: node.x,
            z: node.z,
            offset: node_idx as f64 * 0.17,
            approaches,
        });
    }

    debug_assert!(nodes.len() == outgoing.len() && nodes.len() == incoming.len());
    let signal_junctions = merge_junctions(signal_junctions);
    RoadGraph { nodes, signal_junctions }
}

/// OSM often maps one intersection as several signal nodes (one per
/// carriageway, or one per stop line). Drawn as they are, a crossing gets a
/// thicket of poles showing every phase at once. Signal nodes closer than
/// 18 m become one junction at their centroid: approaches on a bearing it
/// already has are dropped, and new ones join the group of the axis they
/// run along, so the whole intersection runs one cycle.
fn merge_junctions(list: Vec<SignalJunction>) -> Vec<SignalJunction> {
    const R2: f64 = 18.0 * 18.0;
    let mut out: Vec<(SignalJunction, f64, f64, f64)> = Vec::new();
    for jn in list {
        let hit = out.iter().position(|(_, sx, sz, n)| {
            let (cx, cz) = (sx / n, sz / n);
            (cx - jn.x).powi(2) + (cz - jn.z).powi(2) < R2
        });
        match hit {
            None => {
                let (x, z) = (jn.x, jn.z);
                out.push((jn, x, z, 1.0));
            }
            Some(i) => {
                let (k, sx, sz, n) = &mut out[i];
                *sx += jn.x;
                *sz += jn.z;
                *n += 1.0;
                let (rx, rz) = (k.approaches[0].dx, k.approaches[0].dz);
                for a in jn.approaches {
                    if k.approaches.iter().any(|b| b.dx * a.dx + b.dz * a.dz > 0.9) {
                        continue;
                    }
                    let dot = rx * a.dx + rz * a.dz;
                    let group = if dot.abs() >= std::f64::consts::FRAC_1_SQRT_2 { 0 } else { 1 };
                    k.approaches.push(Approach { dx: a.dx, dz: a.dz, group });
                }
            }
        }
    }
    out.into_iter()
        .map(|(mut k, sx, sz, n)| {
            k.x = sx / n;
            k.z = sz / n;
            k
        })
        .collect()
}

pub fn is_drivable(highway_class: &str, tags: &std::collections::HashMap<String, String>) -> bool {
    if NON_DRIVABLE.contains(&highway_class) {
        return false;
    }
    let denied = |v: Option<&String>| matches!(v.map(|s| s.as_str()), Some("no") | Some("private"));
    if denied(tags.get("access")) || denied(tags.get("vehicle")) || denied(tags.get("motor_vehicle")) {
        return false;
    }
    true
}

/// -1 / 0 / +1, same convention as `roadgraph.js::oneWay`.
pub fn one_way(tags: &std::collections::HashMap<String, String>) -> i8 {
    match tags.get("oneway").map(|s| s.as_str()) {
        Some("-1") => -1,
        Some("yes") | Some("1") | Some("true") => 1,
        _ if tags.get("junction").map(|s| s.as_str()) == Some("roundabout") => 1,
        _ => 0,
    }
}
