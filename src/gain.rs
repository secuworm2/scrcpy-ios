//! Pointer gain table: how far the iPhone's AssistiveTouch pointer travels for one HID report of a given size.
//!
//! The curve depends on the iPhone's "tracking speed" slider, so it is measured per user (`--calibrate`, see
//! calibrate.rs) and stored as text in the data directory. Travel is kept as a fraction of the video frame
//! width so the same table works for any window size and any iPhone model.

use std::io;
use std::path::Path;

/// Report sizes that are tried, largest first. 96 and 127 are left out: one report of those crosses the screen.
pub const SIZES: [i32; 12] = [64, 48, 32, 24, 16, 12, 8, 6, 4, 3, 2, 1];

const HEADER: &str = "# scrcpy-ios pointer gain, written by --calibrate\n# report_size travel_per_report_as_fraction_of_frame_width\n";

#[derive(Debug, Clone, PartialEq)]
pub struct Gain {
    /// (report size in HID units, travel per report as a fraction of the frame width), largest first.
    pub steps: Vec<(i32, f64)>,
}

impl Gain {
    /// Measured on iPhone 8 / iOS 15.6 with one particular tracking-speed setting; used until `--calibrate` has run.
    pub fn builtin() -> Gain {
        const PX_AT_750: [(i32, f64); 12] = [
            (64, 559.5),
            (48, 390.0),
            (32, 218.5),
            (24, 143.7),
            (16, 92.75),
            (12, 67.3),
            (8, 43.3),
            (6, 30.8),
            (4, 18.35),
            (3, 12.2),
            (2, 7.42),
            (1, 3.73),
        ];
        Gain { steps: PX_AT_750.iter().map(|&(s, px)| (s, px / 750.0)).collect() }
    }

    /// Builds a table from measurements. Sorts largest first and drops entries that break the rule that a
    /// bigger report always travels further (a bad measurement would otherwise corrupt the planner).
    /// `None` when too few usable sizes remain.
    pub fn from_measured(mut measured: Vec<(i32, f64)>) -> Option<Gain> {
        measured.retain(|&(s, f)| s > 0 && f.is_finite() && f > 0.0);
        measured.sort_by(|a, b| b.0.cmp(&a.0));
        measured.dedup_by_key(|e| e.0);
        let mut steps: Vec<(i32, f64)> = Vec::new();
        for (s, f) in measured {
            if steps.last().map_or(true, |&(_, prev)| f < prev) {
                steps.push((s, f));
            }
        }
        (steps.len() >= 5).then_some(Gain { steps })
    }

    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        for (s, f) in &self.steps {
            out.push_str(&format!("{s} {f:.6}\n"));
        }
        out
    }

    pub fn parse(text: &str) -> Option<Gain> {
        let mut measured = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut it = line.split_whitespace();
            let s: i32 = it.next()?.parse().ok()?;
            let f: f64 = it.next()?.parse().ok()?;
            measured.push((s, f));
        }
        Gain::from_measured(measured)
    }

    pub fn load(path: &Path) -> Option<Gain> {
        Gain::parse(&std::fs::read_to_string(path).ok()?)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_is_valid_and_monotonic() {
        let g = Gain::builtin();
        assert_eq!(g.steps.len(), SIZES.len());
        assert_eq!(Gain::from_measured(g.steps.clone()).as_ref(), Some(&g));
    }

    #[test]
    fn text_round_trip() {
        let g = Gain::builtin();
        let back = Gain::parse(&g.to_text()).unwrap();
        for (a, b) in g.steps.iter().zip(&back.steps) {
            assert_eq!(a.0, b.0);
            assert!((a.1 - b.1).abs() < 1e-6);
        }
    }

    #[test]
    fn non_monotonic_and_bad_entries_are_dropped() {
        // largest first it reads 16, 8, 6, 4, 3, 2, 1 with travel .12 .06 .02 .03 .009 .01 .005:
        // 4 (.03) and 2 (.01) travel further than the next larger size, so they are the bad ones
        let g = Gain::from_measured(vec![
            (1, 0.005),
            (2, 0.010),
            (3, 0.009),
            (4, 0.030),
            (6, 0.020),
            (8, 0.060),
            (12, f64::NAN),
            (16, 0.12),
        ])
        .unwrap();
        let sizes: Vec<i32> = g.steps.iter().map(|e| e.0).collect();
        assert_eq!(sizes, vec![16, 8, 6, 3, 1]);
    }

    #[test]
    fn too_few_sizes_is_rejected() {
        assert!(Gain::from_measured(vec![(8, 0.05), (4, 0.02)]).is_none());
        assert!(Gain::parse("garbage").is_none());
    }
}
