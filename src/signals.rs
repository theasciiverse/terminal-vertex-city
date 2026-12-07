/// Direct port of `traffic-signals.js`: coordinated two-direction timing,
/// 12s green, 3s amber, 1s all-red, repeating every 32s. Amber covers both
/// the green->red and red->green transitions (a brief all-stop clearance on
/// the way back to green), matching a real signal's behaviour.
pub const CYCLE_SECONDS: f64 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Green,
    Amber,
    Red,
}

impl Phase {
    pub fn color(self) -> (u8, u8, u8) {
        match self {
            Phase::Red => (255, 60, 48),
            Phase::Amber => (255, 176, 40),
            Phase::Green => (70, 220, 90),
        }
    }
}

/// `group` (0 or 1, from `roadgraph::Approach`) picks which half of the
/// junction is on which phase; `offset` (per-junction) staggers junctions so
/// a whole city doesn't blink in unison.
pub fn signal_state(seconds: f64, group: u8, offset: f64) -> Phase {
    let shifted = seconds + offset + if group != 0 { 16.0 } else { 0.0 };
    let phase = shifted.rem_euclid(CYCLE_SECONDS);
    if phase < 12.0 {
        Phase::Green
    } else if phase < 15.0 {
        Phase::Amber
    } else {
        Phase::Red
    }
}
