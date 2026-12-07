use std::time::{SystemTime, UNIX_EPOCH};

use crate::math::Vec3;

/// Real solar position, direct port of `astro.js`'s four functions
/// (`julianDay`, `sunPos`, `lst`, `altAz`), low-precision-almanac accuracy
/// (sun position to within about a degree). Pure functions, no dependencies,
/// same as upstream. Replaces the fixed sun direction the renderer used
/// through Phase 2, confirmed by the user's own feedback that the fixed
/// angle read as permanent early-morning/dusk lighting ("feels like walking
/// at night").
const D2R: f64 = std::f64::consts::PI / 180.0;
const R2D: f64 = 180.0 / std::f64::consts::PI;

/// Julian day number for a Unix timestamp (seconds since epoch), UTC.
fn julian_day(unix_secs: f64) -> f64 {
    // 2440587.5 = JD at 1970-01-01T00:00:00Z.
    unix_secs / 86400.0 + 2440587.5
}

/// Apparent right ascension (hours) and declination (degrees) of the sun.
fn sun_pos(jd: f64) -> (f64, f64) {
    let n = jd - 2451545.0;
    let l = (280.460 + 0.9856474 * n).rem_euclid(360.0);
    let g = (357.528 + 0.9856003 * n).rem_euclid(360.0);
    let lambda = (l + 1.915 * (g * D2R).sin() + 0.020 * (2.0 * g * D2R).sin()).rem_euclid(360.0);
    let eps = 23.439 - 0.0000004 * n;
    let mut ra = (eps * D2R).cos() * (lambda * D2R).sin();
    ra = ra.atan2((lambda * D2R).cos()) * R2D;
    if ra < 0.0 {
        ra += 360.0;
    }
    let dec = ((eps * D2R).sin() * (lambda * D2R).sin()).asin() * R2D;
    (ra / 15.0, dec) // ra in hours
}

/// Local sidereal time, in hours.
fn lst(jd: f64, lon: f64) -> f64 {
    let n = jd - 2451545.0;
    let gmst = (18.697374558 + 24.06570982441908 * n).rem_euclid(24.0);
    (gmst + lon / 15.0).rem_euclid(24.0)
}

/// Equatorial to horizontal coordinates. `ra_h` in hours, everything else
/// degrees. Returns (altitude, azimuth), azimuth measured from north,
/// increasing eastward, same convention `astro.js::altAz` uses.
fn alt_az(ra_h: f64, dec_d: f64, jd: f64, lat: f64, lon: f64) -> (f64, f64) {
    let ra = ra_h * 15.0;
    let sid = lst(jd, lon) * 15.0;
    let ha = (sid - ra) * D2R;
    let dec_r = dec_d * D2R;
    let lat_r = lat * D2R;
    let alt = (dec_r.sin() * lat_r.sin() + dec_r.cos() * lat_r.cos() * ha.cos()).asin() * R2D;
    let mut az = (-ha.sin()).atan2(dec_r.tan() * lat_r.cos() - lat_r.sin() * ha.cos()) * R2D;
    if az < 0.0 {
        az += 360.0;
    }
    (alt, az)
}

/// Real sun direction (unit vector, pointing from the ground toward the sun)
/// for `lat`/`lon`, right now. `x` = east, `y` = up, `z` = north, this
/// project's world-axis convention (see `osm::Projection`).
#[allow(dead_code)]
pub fn sun_direction_now(lat: f64, lon: f64) -> Vec3 {
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    sun_direction_at(lat, lon, unix_secs)
}

/// As `sun_direction_now`, at `unix_secs`.
pub fn sun_direction_at(lat: f64, lon: f64, unix_secs: f64) -> Vec3 {
    let jd = julian_day(unix_secs);
    let (ra, dec) = sun_pos(jd);
    let (alt, az) = alt_az(ra, dec, jd, lat, lon);

    let alt_r = alt * D2R;
    let az_r = az * D2R;
    Vec3::new(az_r.sin() * alt_r.cos(), alt_r.sin(), az_r.cos() * alt_r.cos())
}
