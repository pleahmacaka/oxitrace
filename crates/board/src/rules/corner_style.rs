// ported from: rules/CornerStyle.java

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CornerStyle {
    Fillet,
    Chamfer,
}

impl CornerStyle {
    pub fn parse(name: Option<&str>) -> CornerStyle {
        match name.map(|n| n.trim().to_uppercase()).as_deref() {
            Some("CHAMFER") => CornerStyle::Chamfer,
            _ => CornerStyle::Fillet,
        }
    }
}

impl std::fmt::Display for CornerStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CornerStyle::Fillet => "fillet",
            CornerStyle::Chamfer => "chamfer",
        })
    }
}
