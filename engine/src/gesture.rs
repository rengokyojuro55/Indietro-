//! The touches behind each "back" action, and the choice of the pairing port. No dependencies, so it's testable
//! anywhere. Points are fractions of the screen, in the iPhone's portrait orientation.

pub const SAMPLE_MS: u64 = 15;
pub const DEFAULT_PORT: u16 = 49152;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A swipe from the left edge: iOS's own back gesture.
    EdgeSwipe,
    /// A tap where the navigation bar's back button sits.
    TopButton,
    /// A drag downwards, which closes sheets.
    PullDown,
}

impl Kind {
    pub fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::EdgeSwipe),
            1 => Some(Self::TopButton),
            2 => Some(Self::PullDown),
            _ => None,
        }
    }
}

/// Raw reports count from 0 to 65535 on both axes.
pub fn units(fraction: f32) -> u16 {
    (fraction.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// A way of delivering the touches. Which ones iOS honours has changed between versions, so the app tries them in
/// order on a test screen and keeps the first that works.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variant {
    /// Raw reports to the touchscreen surface, which need a media stream, instead of Indigo events, which don't.
    pub raw_reports: bool,
    /// Mark the swipe as coming from the left edge of the screen.
    pub left_edge: bool,
    /// Where the edge swipe starts, as a fraction of the width.
    pub start: f32,
}

pub const VARIANTS: [Variant; 5] = [
    Variant { raw_reports: false, left_edge: false, start: 0.0 },
    Variant { raw_reports: false, left_edge: false, start: 0.02 },
    Variant { raw_reports: false, left_edge: true, start: 0.0 },
    Variant { raw_reports: true, left_edge: false, start: 0.0 },
    Variant { raw_reports: true, left_edge: false, start: 0.02 },
];

/// The points to touch, `SAMPLE_MS` apart, as fractions of the screen; the finger lifts at the last one. `x` and `y`
/// are the point to touch; a swipe from the edge only uses `y`.
pub fn samples(kind: Kind, x: f32, y: f32, start: f32) -> Vec<(f32, f32)> {
    let clamp = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let (x, y) = (clamp(x), clamp(y));
    match kind {
        // Past half the screen and still moving when it lifts, so the pop completes.
        Kind::EdgeSwipe => line((start, y), (0.75, y), 20),
        // About 75 ms on the same spot.
        Kind::TopButton => vec![(x, y); 5],
        Kind::PullDown => line((x, y), (x, (y + 0.65).min(0.95)), 20),
    }
}

fn line(from: (f32, f32), to: (f32, f32), steps: u16) -> Vec<(f32, f32)> {
    (0..=steps)
        .map(|i| {
            let t = f32::from(i) / f32::from(steps);
            (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
        })
        .collect()
}

/// Ports to try, best first: the services whose auth tag matches our pairing file (as idevice_pair does), then the
/// others, then the usual port. `services` has one "port\tidentifier\tauthTag" line per Bonjour answer.
pub fn ports(services: &str, is_ours: impl Fn(&str, &str) -> bool) -> Vec<u16> {
    let (mut ours, mut others) = (Vec::new(), Vec::new());
    for line in services.lines() {
        let mut fields = line.split('\t');
        let Some(port) = fields.next().and_then(|p| p.trim().parse::<u16>().ok()).filter(|p| *p != 0) else {
            continue;
        };
        let (identifier, tag) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""));
        if is_ours(identifier, tag) { ours.push(port) } else { others.push(port) }
    }
    let mut result = Vec::new();
    for port in ours.into_iter().chain(others).chain([DEFAULT_PORT]) {
        if !result.contains(&port) {
            result.push(port);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_swipe_goes_right_from_where_the_variant_says() {
        for variant in VARIANTS {
            let s = samples(Kind::EdgeSwipe, 0.9, 0.5, variant.start);
            assert_eq!(s[0], (variant.start, 0.5));
            assert!(s.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 == w[0].1));
            assert!(s.last().unwrap().0 > 0.6);
            // A flick, neither too slow nor so short that iOS misses it.
            assert!((250..400).contains(&(s.len() as u64 * SAMPLE_MS)));
        }
    }

    #[test]
    fn tap_stays_put() {
        let s = samples(Kind::TopButton, 0.07, 0.095, 0.0);
        assert!(s.iter().all(|p| *p == (0.07, 0.095)));
        assert!((40..=100).contains(&(s.len() as u64 * SAMPLE_MS)));
    }

    #[test]
    fn pull_down_goes_down_and_stays_clear_of_the_home_bar() {
        for y in [0.0, 0.12, 0.5, 0.9] {
            let s = samples(Kind::PullDown, 0.5, y, 0.0);
            assert!(s.windows(2).all(|w| w[1].1 >= w[0].1 && w[1].0 == w[0].0));
            assert!(s.last().unwrap().1 <= 0.95001);
        }
    }

    #[test]
    fn odd_values_are_clamped() {
        assert_eq!((units(-1.0), units(0.5), units(2.0)), (0, 32768, 65535));
        assert_eq!(samples(Kind::TopButton, f32::NAN, 7.0, 0.0)[0], (0.0, 1.0));
        assert_eq!(Kind::from_raw(9), None);
    }

    #[test]
    fn our_own_port_comes_first() {
        let list = "50001\tA\tx\n50002\tB\ty\n\nnope\tC\tz\n0\tD\tw\n50001\tA\tx";
        assert_eq!(ports(list, |id, tag| id == "B" && tag == "y"), [50002, 50001, DEFAULT_PORT]);
        assert_eq!(ports("", |_, _| true), [DEFAULT_PORT]);
        assert_eq!(ports("49152", |_, _| false), [DEFAULT_PORT]);
    }
}
