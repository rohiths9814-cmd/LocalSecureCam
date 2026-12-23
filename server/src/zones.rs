//! Watch zones: the parts of a camera's picture where a person counts.
//!
//! A zone is a rectangle given as fractions (0 to 1) of the camera's picture
//! as it is recorded, before any `person_rotate`, so it matches the
//! thumbnails the app draws it on. A person counts when the point between
//! their feet (the bottom middle of their box) is inside a zone. With no
//! zones, the whole picture counts.

use serde::{Deserialize, Serialize};

use crate::detect::Person;

/// Most zones one camera can have.
pub const MAX_ZONES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Zone {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// Checks zones sent by the app. Returns why they can't be used.
pub fn check(zones: &[Zone]) -> Result<(), String> {
    if zones.len() > MAX_ZONES {
        return Err(format!("at most {MAX_ZONES} zones per camera"));
    }
    for z in zones {
        let ok = [z.x, z.y, z.w, z.h].iter().all(|v| v.is_finite())
            && z.x >= 0.0
            && z.y >= 0.0
            && z.w >= 0.02
            && z.h >= 0.02
            && z.x + z.w <= 1.0001
            && z.y + z.h <= 1.0001;
        if !ok {
            return Err("each zone must lie inside the picture and not be tiny".into());
        }
    }
    Ok(())
}

/// Where a person stands, as fractions of the recorded (unturned) picture.
/// `w` and `h` are the size of the picture the person was found in, which
/// was turned `rotate` degrees clockwise.
fn feet(p: &Person, w: f32, h: f32, rotate: u16) -> (f32, f32) {
    let u = ((p.x0 + p.x1) / 2.0 / w).clamp(0.0, 1.0);
    let v = (p.y1 / h).clamp(0.0, 1.0);
    // Undo the turn: a point (u, v) in the turned picture came from here.
    match rotate % 360 {
        90 => (v, 1.0 - u),
        180 => (1.0 - u, 1.0 - v),
        270 => (1.0 - v, u),
        _ => (u, v),
    }
}

/// True when the person stands in one of the zones, or there are none.
pub fn counts(zones: &[Zone], p: &Person, w: u32, h: u32, rotate: u16) -> bool {
    if zones.is_empty() || w == 0 || h == 0 {
        return true;
    }
    let (x, y) = feet(p, w as f32, h as f32, rotate);
    zones.iter().any(|z| z.contains(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(x0: f32, y0: f32, x1: f32, y1: f32) -> Person {
        Person {
            score: 0.9,
            x0,
            y0,
            x1,
            y1,
        }
    }

    #[test]
    fn feet_decide() {
        // The bottom half of a 100x100 picture.
        let z = [Zone {
            x: 0.0,
            y: 0.5,
            w: 1.0,
            h: 0.5,
        }];
        assert!(counts(&z, &person(40.0, 30.0, 60.0, 90.0), 100, 100, 0));
        assert!(!counts(&z, &person(40.0, 5.0, 60.0, 40.0), 100, 100, 0));
        assert!(counts(&[], &person(40.0, 5.0, 60.0, 40.0), 100, 100, 0));
    }

    #[test]
    fn turned_pictures_map_back() {
        // Recorded picture 200 wide, 100 tall; zone = its right half.
        let z = [Zone {
            x: 0.5,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        }];
        // Turned 270 clockwise the picture is 100 wide, 200 tall, and the
        // recorded right side ends up at the top.
        let top = person(40.0, 10.0, 60.0, 80.0);
        let bottom = person(40.0, 120.0, 60.0, 190.0);
        assert!(counts(&z, &top, 100, 200, 270));
        assert!(!counts(&z, &bottom, 100, 200, 270));
        // Turned 90 clockwise, the recorded right side ends up at the bottom.
        assert!(counts(&z, &bottom, 100, 200, 90));
        assert!(!counts(&z, &top, 100, 200, 90));
    }

    #[test]
    fn checks_what_the_app_sends() {
        let ok = Zone {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        };
        assert!(check(&[ok]).is_ok());
        assert!(check(&[Zone { w: 0.95, ..ok }]).is_err());
        assert!(check(&[Zone { w: 0.0, ..ok }]).is_err());
        assert!(check(&[Zone { x: f32::NAN, ..ok }]).is_err());
        assert!(check(&[ok; MAX_ZONES + 1]).is_err());
    }
}
