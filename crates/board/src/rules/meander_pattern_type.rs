// ported from: rules/MeanderPatternType.java

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MeanderPatternType {
    SingleTrack,
    DiffPair,
    DiffPairSkew,
}

impl MeanderPatternType {
    pub const VALUES: [MeanderPatternType; 3] = [
        MeanderPatternType::SingleTrack,
        MeanderPatternType::DiffPair,
        MeanderPatternType::DiffPairSkew,
    ];

    pub fn parse(name: Option<&str>) -> MeanderPatternType {
        let Some(name) = name.filter(|n| !n.trim().is_empty()) else {
            return MeanderPatternType::SingleTrack;
        };

        match name.trim().to_uppercase().replace('-', "_").as_str() {
            "DIFF_PAIR" | "DIFFPAIR" | "DIFFERENTIAL_PAIR" | "DIFFERENTIAL" => {
                MeanderPatternType::DiffPair
            }
            "DIFF_PAIR_SKEW" | "DIFFPAIR_SKEW" | "SKEW" | "DIFFERENTIAL_PAIR_SKEW" => {
                MeanderPatternType::DiffPairSkew
            }
            _ => MeanderPatternType::SingleTrack,
        }
    }
}

impl std::fmt::Display for MeanderPatternType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MeanderPatternType::SingleTrack => "single_track",
            MeanderPatternType::DiffPair => "diff_pair",
            MeanderPatternType::DiffPairSkew => "diff_pair_skew",
        })
    }
}
