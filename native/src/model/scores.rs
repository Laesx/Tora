//! User scores in the account's score format (port of `src/lib/scores.ts`). Scores are stored and synced
//! on 0–100 (0 = unscored); the format only changes how they are shown and entered.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScoreFormat {
    #[default]
    Point100,
    Point10Decimal,
    Point10,
    Point5,
    Point3,
}

pub struct ScoreScale {
    /// Highest value in the format's own unit
    pub max: f64,
    pub step: f64,
    pub suffix: &'static str,
    /// Typed into a field; otherwise picked from `presets` (stars, smileys)
    pub numeric: bool,
    /// Quick picks, best first
    pub presets: &'static [f64],
}

const SMILEYS: [&str; 4] = ["", "🙁", "😐", "🙂"];
/// What AniList stores for each POINT_3 value
const POINT_3_TO_100: [f64; 4] = [0., 35., 60., 85.];

impl ScoreFormat {
    pub const ALL: [Self; 5] =
        [Self::Point100, Self::Point10Decimal, Self::Point10, Self::Point5, Self::Point3];

    pub fn id(self) -> &'static str {
        match self {
            Self::Point100 => "POINT_100",
            Self::Point10Decimal => "POINT_10_DECIMAL",
            Self::Point10 => "POINT_10",
            Self::Point5 => "POINT_5",
            Self::Point3 => "POINT_3",
        }
    }

    pub fn parse(id: &str) -> Self {
        Self::ALL.into_iter().find(|f| f.id() == id).unwrap_or_default()
    }

    pub fn scale(self) -> ScoreScale {
        let (max, step, suffix, numeric, presets): (f64, f64, _, _, &'static [f64]) = match self {
            Self::Point100 => (100., 1., "/100", true, &[100., 90., 80., 70.]),
            Self::Point10Decimal => (10., 0.1, "/10", true, &[10., 9., 8., 7.]),
            Self::Point10 => (10., 1., "/10", true, &[10., 9., 8., 7.]),
            Self::Point5 => (5., 1., "/5", false, &[5., 4., 3., 2., 1.]),
            Self::Point3 => (3., 1., "", false, &[3., 2., 1.]),
        };
        ScoreScale { max, step, suffix, numeric, presets }
    }

    /// The values a menu offers, best first: all of them, or steps of 10 for the 100 points.
    pub fn choices(self) -> Vec<f64> {
        let (from, step) = match self {
            Self::Point100 => (10, 10.),
            Self::Point10Decimal | Self::Point10 => (10, 1.),
            Self::Point5 => (5, 1.),
            Self::Point3 => (3, 1.),
        };
        (1..=from).rev().map(|n| n as f64 * step).collect()
    }

    /// Stored 0–100 → the format's value (0 = unscored; a scored entry never rounds down to 0).
    pub fn value(self, score: f64) -> f64 {
        if score.is_nan() || score <= 0. {
            return 0.;
        }
        match self {
            Self::Point100 => score.round(),
            Self::Point10Decimal => (score.round() / 10.).max(0.1),
            Self::Point10 => (score / 10.).round().max(1.),
            Self::Point5 => (score / 20.).round().max(1.),
            Self::Point3 if score >= 61. => 3.,
            Self::Point3 if score >= 36. => 2.,
            Self::Point3 => 1.,
        }
    }

    /// The format's value → stored 0–100 (clamped; 0 clears the score).
    pub fn stored(self, value: f64) -> f64 {
        let v = if value.is_finite() { value.clamp(0., self.scale().max) } else { 0. };
        match self {
            Self::Point100 => v.round(),
            Self::Point10Decimal => (v * 10.).round(),
            Self::Point10 => v.round() * 10.,
            Self::Point5 => v.round() * 20.,
            Self::Point3 => POINT_3_TO_100[v.round() as usize],
        }
    }

    /// A value of the format as text: "85", "7.5", "8", "4★", "🙂"; "" for 0.
    pub fn value_label(self, value: f64) -> String {
        if value <= 0. {
            return String::new();
        }
        match self {
            Self::Point10Decimal => {
                let text = format!("{value:.1}");
                text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
            }
            Self::Point5 => format!("{value}★"),
            Self::Point3 => SMILEYS.get(value as usize).unwrap_or(&"").to_string(),
            _ => value.to_string(),
        }
    }

    /// A stored score as the format shows it; "" when unscored.
    pub fn label(self, score: f64) -> String {
        self.value_label(self.value(score))
    }

    /// "8/10", "4★", "🙂": a score in a sentence.
    pub fn label_of(self, score: f64) -> String {
        let suffix = if self.scale().numeric { self.scale().suffix } else { "" };
        format!("{}{suffix}", self.label(score))
    }
}

#[cfg(test)]
mod tests {
    use super::ScoreFormat::*;
    use super::*;

    #[test]
    fn stored_scores_in_every_format() {
        for (format, score, label) in [
            (Point100, 85., "85"),
            (Point10Decimal, 75., "7.5"),
            (Point10Decimal, 80., "8"),
            (Point10, 75., "8"),
            (Point5, 80., "4★"),
            (Point3, 85., "🙂"),
            (Point3, 60., "😐"),
            (Point3, 35., "🙁"),
            (Point10, 0., ""),
        ] {
            assert_eq!(format.label(score), label, "{format:?} {score}");
        }
    }

    #[test]
    fn a_low_score_is_never_shown_as_unscored() {
        assert_eq!(Point10.value(2.), 1.);
        assert_eq!(Point5.value(3.), 1.);
        assert_eq!(Point10Decimal.value(0.4), 0.1);
    }

    #[test]
    fn values_survive_a_round_trip() {
        for format in ScoreFormat::ALL {
            let scale = format.scale();
            let mut v = scale.step;
            while v <= scale.max {
                let back = format.value(format.stored(v));
                assert!((back - v).abs() < 1e-9, "{format:?} {v} came back as {back}");
                v = ((v + scale.step) * 10.).round() / 10.;
            }
            assert_eq!(ScoreFormat::parse(format.id()), format);
        }
        assert_eq!(ScoreFormat::parse("POINT_7"), Point100);
    }

    #[test]
    fn input_is_clamped() {
        assert_eq!(Point10.stored(11.), 100.);
        assert_eq!(Point10.stored(-1.), 0.);
        assert_eq!(Point10.stored(f64::NAN), 0.);
        assert_eq!(Point3.stored(2.), 60.);
    }
}
