// ported from: board/model/structure/Unit.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Mil,
    Inch,
    Mm,
    Um,
}

impl Unit {
    fn micrometers(self) -> f64 {
        match self {
            Unit::Mil => 25.4,
            Unit::Inch => 25_400.0,
            Unit::Mm => 1000.0,
            Unit::Um => 1.0,
        }
    }

    pub fn scale(value: f64, from: Unit, to: Unit) -> f64 {
        value * from.micrometers() / to.micrometers()
    }

    pub fn from_string(string: &str) -> Option<Unit> {
        match string.to_uppercase().as_str() {
            "MIL" => Some(Unit::Mil),
            "INCH" => Some(Unit::Inch),
            "MM" => Some(Unit::Mm),
            "UM" => Some(Unit::Um),
            _ => None,
        }
    }
}

impl std::fmt::Display for Unit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Unit::Mil => "mil",
            Unit::Inch => "inch",
            Unit::Mm => "mm",
            Unit::Um => "um",
        };

        f.write_str(name)
    }
}
