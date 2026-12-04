// ported from: board/model/structure/AngleRestriction.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngleRestriction {
    None,
    FortyfiveDegree,
    NinetyDegree,
}

impl AngleRestriction {
    pub fn value_of(i: i32) -> AngleRestriction {
        match i {
            0 => AngleRestriction::None,
            1 => AngleRestriction::FortyfiveDegree,
            2 => AngleRestriction::NinetyDegree,
            _ => panic!("AngleRestriction index {i} out of range"),
        }
    }

    pub fn value(self) -> i32 {
        self as i32
    }
}
