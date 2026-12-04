// ported from: rules/NetMeanderConstraint.java

use super::corner_style::CornerStyle;
use super::meander_pattern_type::MeanderPatternType;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetMeanderConstraint {
    pub min_amplitude: f64,
    pub max_amplitude: f64,
    pub spacing: f64,
    pub corner_style: CornerStyle,
    pub radius_percentage: f64,
    pub single_sided: bool,
}

pub struct MeanderOverrides {
    pub min_amplitude: Option<f64>,
    pub max_amplitude: Option<f64>,
    pub spacing: Option<f64>,
    pub corner_style: Option<CornerStyle>,
    pub radius_percentage: Option<f64>,
    pub single_sided: Option<bool>,
}

impl NetMeanderConstraint {
    pub const DEFAULT_MIN_AMPLITUDE_MM: f64 = 0.2;
    pub const DEFAULT_MAX_AMPLITUDE_MM: f64 = 1.0;
    pub const DEFAULT_SPACING_SINGLE_TRACK_MM: f64 = 0.6;
    pub const DEFAULT_SPACING_DIFF_PAIR_MM: f64 = 1.0;
    pub const DEFAULT_SPACING_DIFF_PAIR_SKEW_MM: f64 = 0.6;
    pub const DEFAULT_CORNER_STYLE: CornerStyle = CornerStyle::Fillet;
    pub const DEFAULT_RADIUS_PERCENTAGE: f64 = 80.0;
    pub const DEFAULT_SINGLE_SIDED: bool = false;

    pub const UNCONSTRAINED: NetMeanderConstraint = NetMeanderConstraint {
        min_amplitude: 0.0,
        max_amplitude: 0.0,
        spacing: 0.0,
        corner_style: Self::DEFAULT_CORNER_STYLE,
        radius_percentage: Self::DEFAULT_RADIUS_PERCENTAGE,
        single_sided: Self::DEFAULT_SINGLE_SIDED,
    };

    pub fn new(
        min_amplitude: f64,
        max_amplitude: f64,
        spacing: f64,
        corner_style: CornerStyle,
        radius_percentage: f64,
        single_sided: bool,
    ) -> NetMeanderConstraint {
        let radius_percentage = radius_percentage.clamp(0.0, 100.0);

        NetMeanderConstraint {
            min_amplitude: if min_amplitude < 0.0 {
                0.0
            } else {
                min_amplitude
            },
            max_amplitude: if max_amplitude < 0.0 {
                0.0
            } else {
                max_amplitude
            },
            spacing: if spacing < 0.0 { 0.0 } else { spacing },
            corner_style,
            radius_percentage,
            single_sided,
        }
    }

    pub fn of_mm(
        min_amp_mm: f64,
        max_amp_mm: f64,
        spacing_mm: f64,
        corner_style: CornerStyle,
        radius_percentage: f64,
        single_sided: bool,
        mm_to_board_scale: f64,
    ) -> NetMeanderConstraint {
        let scale = if mm_to_board_scale > 0.0 {
            mm_to_board_scale
        } else {
            1.0
        };

        NetMeanderConstraint::new(
            min_amp_mm * scale,
            max_amp_mm * scale,
            spacing_mm * scale,
            corner_style,
            radius_percentage,
            single_sided,
        )
    }

    pub fn create_default_preset(
        pattern: MeanderPatternType,
        mm_to_board_scale: f64,
    ) -> NetMeanderConstraint {
        let spacing_mm = match pattern {
            MeanderPatternType::DiffPair => Self::DEFAULT_SPACING_DIFF_PAIR_MM,
            MeanderPatternType::DiffPairSkew => Self::DEFAULT_SPACING_DIFF_PAIR_SKEW_MM,
            MeanderPatternType::SingleTrack => Self::DEFAULT_SPACING_SINGLE_TRACK_MM,
        };

        NetMeanderConstraint::of_mm(
            Self::DEFAULT_MIN_AMPLITUDE_MM,
            Self::DEFAULT_MAX_AMPLITUDE_MM,
            spacing_mm,
            Self::DEFAULT_CORNER_STYLE,
            Self::DEFAULT_RADIUS_PERCENTAGE,
            Self::DEFAULT_SINGLE_SIDED,
            mm_to_board_scale,
        )
    }

    pub fn from_dsn(
        overrides: &MeanderOverrides,
        dsn_to_board: Option<&dyn Fn(f64) -> f64>,
        fallback: Option<&NetMeanderConstraint>,
    ) -> NetMeanderConstraint {
        let base = fallback.copied().unwrap_or(Self::UNCONSTRAINED);
        let convert = |v: f64| dsn_to_board.map_or(v, |t| t(v));
        let given = |v: Option<f64>| v.filter(|&v| v >= 0.0);

        let mut resolved_max = given(overrides.max_amplitude).map_or(base.max_amplitude, convert);
        let mut resolved_min = given(overrides.min_amplitude).map_or(base.min_amplitude, convert);

        if resolved_max > 0.0 && resolved_min > resolved_max {
            std::mem::swap(&mut resolved_min, &mut resolved_max);
        }

        NetMeanderConstraint::new(
            resolved_min,
            resolved_max,
            given(overrides.spacing).map_or(base.spacing, convert),
            overrides.corner_style.unwrap_or(base.corner_style),
            given(overrides.radius_percentage).unwrap_or(base.radius_percentage),
            overrides.single_sided.unwrap_or(base.single_sided),
        )
    }

    pub fn has_amplitude(&self) -> bool {
        self.max_amplitude > 0.0
    }

    pub fn has_spacing(&self) -> bool {
        self.spacing > 0.0
    }

    pub fn is_constrained(&self) -> bool {
        self.has_amplitude() || self.has_spacing()
    }

    pub fn is_valid(&self) -> bool {
        !(self.max_amplitude > 0.0 && self.min_amplitude > self.max_amplitude)
    }

    pub fn with_amplitude(&self, min: f64, max: f64) -> NetMeanderConstraint {
        NetMeanderConstraint::new(
            min,
            max,
            self.spacing,
            self.corner_style,
            self.radius_percentage,
            self.single_sided,
        )
    }

    pub fn with_spacing(&self, spacing: f64) -> NetMeanderConstraint {
        NetMeanderConstraint::new(
            self.min_amplitude,
            self.max_amplitude,
            spacing,
            self.corner_style,
            self.radius_percentage,
            self.single_sided,
        )
    }

    pub fn with_corner_style(&self, corner_style: CornerStyle) -> NetMeanderConstraint {
        NetMeanderConstraint::new(
            self.min_amplitude,
            self.max_amplitude,
            self.spacing,
            corner_style,
            self.radius_percentage,
            self.single_sided,
        )
    }

    pub fn with_radius_percentage(&self, radius_percentage: f64) -> NetMeanderConstraint {
        NetMeanderConstraint::new(
            self.min_amplitude,
            self.max_amplitude,
            self.spacing,
            self.corner_style,
            radius_percentage,
            self.single_sided,
        )
    }

    pub fn with_single_sided(&self, single_sided: bool) -> NetMeanderConstraint {
        NetMeanderConstraint::new(
            self.min_amplitude,
            self.max_amplitude,
            self.spacing,
            self.corner_style,
            self.radius_percentage,
            single_sided,
        )
    }
}
