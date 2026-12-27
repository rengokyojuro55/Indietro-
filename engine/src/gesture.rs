//! The touches behind each "back" action, and the choice of the pairing port. No dependencies, so it's testable
//! anywhere. Screen units go from 0 to 65535 on both axes, in the iPhone's portrait orientation.

pub const SAMPLE_MS: u64 = 12;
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

fn units(fraction: f32) -> u16 {
    if fraction.is_nan() {
        return 0;
    }
    (fraction.clamp(0.0, 1.0) * 65535.0).round() as u16
}

/// The contact samples to send, `SAMPLE_MS` apart; the finger lifts at the last one. `x` and `y` are the point to
/// touch; a swipe from the edge only uses `y`.
pub fn samples(kind: Kind, x: f32, y: f32) -> Vec<(u16, u16)> {
    match kind {
        // Past half the screen and still moving when it lifts, so the pop completes.
        Kind::EdgeSwipe => line((0.0, y), (0.75, y), 14),
        // About 50 ms on the same spot.
        Kind::TopButton => vec![(units(x), units(y)); 5],
        Kind::PullDown => line((x, y), (x, (y + 0.65).min(0.95)), 18),
    }
}

fn line(from: (f32, f32), to: (f32, f32), steps: u16) -> Vec<(u16, u16)> {
    (0..=steps)
        .map(|i| {
            let t = f32::from(i) / f32::from(steps);
            (units(from.0 + (to.0 - from.0) * t), units(from.1 + (to.1 - from.1) * t))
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
    fn edge_swipe_starts_at_the_very_edge_and_goes_right() {
        let s = samples(Kind::EdgeSwipe, 0.9, 0.5);
        assert_eq!(s[0], (0, 32768));
        assert!(s.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 == w[0].1));
        assert!(s.last().unwrap().0 > 40000);
        // A fast flick, not a slow drag.
        assert!(s.len() as u64 * SAMPLE_MS < 250);
    }

    #[test]
    fn tap_stays_put() {
        let s = samples(Kind::TopButton, 0.07, 0.095);
        assert!(s.iter().all(|p| *p == s[0]));
        assert!((40..=100).contains(&(s.len() as u64 * SAMPLE_MS)));
    }

    #[test]
    fn pull_down_goes_down_and_stays_clear_of_the_home_bar() {
        for y in [0.0, 0.12, 0.5, 0.9] {
            let s = samples(Kind::PullDown, 0.5, y);
            assert!(s.windows(2).all(|w| w[1].1 >= w[0].1 && w[1].0 == w[0].0));
            assert!(s.last().unwrap().1 <= units(0.95));
        }
    }

    #[test]
    fn odd_values_are_clamped() {
        assert_eq!((units(-1.0), units(2.0), units(f32::NAN)), (0, 65535, 0));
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
