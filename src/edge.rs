// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
//! Pure geometry: when the cursor leaves one PC and where it lands on the other.
use crate::proto::Side;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}
pub type Pt = (i32, i32);

pub fn bounds(m: &[Rect]) -> Rect {
    m.iter().copied().reduce(|a, b| Rect { l: a.l.min(b.l), t: a.t.min(b.t), r: a.r.max(b.r), b: a.b.max(b.b) })
        .unwrap_or(Rect { l: 0, t: 0, r: 1, b: 1 })
}

fn along(m: &[Rect], p: Pt, side: Side) -> u16 {
    let b = bounds(m);
    let (v, lo, hi) = match side {
        Side::Left | Side::Right => (p.1, b.t, b.b),
        _ => (p.0, b.l, b.r),
    };
    let span = (hi - lo - 1).max(1) as i64;
    (((v - lo) as i64).clamp(0, span) * 65535 / span) as u16
}

/// Our own mouse: touching the outermost pixel is enough.
pub fn touches(m: &[Rect], p: Pt, side: Side) -> Option<u16> {
    let b = bounds(m);
    let hit = match side {
        Side::Left => p.0 <= b.l,
        Side::Right => p.0 >= b.r - 1,
        Side::Top => p.1 <= b.t,
        Side::Bottom => p.1 >= b.b - 1,
    };
    hit.then(|| along(m, p, side))
}

/// Cursor driven from the other PC: must be pushed past the edge, so it does not flicker back.
pub fn passes(m: &[Rect], p: Pt, side: Side) -> Option<u16> {
    let b = bounds(m);
    let hit = match side {
        Side::Left => p.0 < b.l,
        Side::Right => p.0 >= b.r,
        Side::Top => p.1 < b.t,
        Side::Bottom => p.1 >= b.b,
    };
    hit.then(|| along(m, p, side))
}

/// Nearest point that is really on a monitor.
pub fn clamp(m: &[Rect], p: Pt) -> Pt {
    m.iter()
        .map(|r| (p.0.clamp(r.l, r.r - 1), p.1.clamp(r.t, r.b - 1)))
        .min_by_key(|q| {
            let (dx, dy) = ((q.0 - p.0) as i64, (q.1 - p.1) as i64);
            dx * dx + dy * dy
        })
        .unwrap_or(p)
}

/// Landing point just inside `side`.
pub fn landing(m: &[Rect], side: Side, at: u16) -> Pt {
    let b = bounds(m);
    let v = |lo: i32, hi: i32| lo + (at as i64 * (hi - lo - 1) as i64 / 65535) as i32;
    const IN: i32 = 3;
    let p = match side {
        Side::Left => (b.l + IN, v(b.t, b.b)),
        Side::Right => (b.r - 1 - IN, v(b.t, b.b)),
        Side::Top => (v(b.l, b.r), b.t + IN),
        Side::Bottom => (v(b.l, b.r), b.b - 1 - IN),
    };
    let on_edge: Vec<Rect> = m.iter().copied().filter(|r| match side {
        Side::Left => r.l == b.l,
        Side::Right => r.r == b.r,
        Side::Top => r.t == b.t,
        Side::Bottom => r.b == b.b,
    }).collect();
    clamp(&on_edge, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HD: Rect = Rect { l: 0, t: 0, r: 1920, b: 1080 };

    #[test]
    fn crossing_and_landing() {
        let m = [HD];
        assert_eq!(touches(&m, (500, 500), Side::Right), None);
        assert_eq!(touches(&m, (1919, 0), Side::Right), Some(0));
        assert_eq!(touches(&m, (1919, 1079), Side::Right), Some(65535));
        assert_eq!(passes(&m, (0, 10), Side::Left), None);
        assert!(passes(&m, (-1, 10), Side::Left).is_some());
        let (x, y) = landing(&[Rect { l: 0, t: 0, r: 1366, b: 768 }], Side::Left, 32768);
        assert_eq!(x, 3);
        assert!((383..=384).contains(&y));
    }
    #[test]
    fn landing_never_bounces_or_leaves_monitors() {
        let m = [HD, Rect { l: 1920, t: 300, r: 3286, b: 1068 }];
        for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            for at in (0..=65535u32).step_by(997) {
                let p = landing(&m, side, at as u16);
                assert!(m.iter().any(|r| p.0 >= r.l && p.0 < r.r && p.1 >= r.t && p.1 < r.b), "{side:?} {p:?}");
                assert_eq!(touches(&m, p, side), None);
            }
        }
    }
    #[test]
    fn clamps_into_gap() {
        let m = [HD, Rect { l: 1920, t: 300, r: 3286, b: 1068 }];
        assert_eq!(clamp(&m, (2500, 100)), (2500, 300));
        assert_eq!(clamp(&m, (100, 100)), (100, 100));
    }
}
