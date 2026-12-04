// ported from: io/KiCadNetClassNames.java

use oxitrace_board::equals_ignore_case;

pub const KICAD_DSN_DEFAULT: &str = "kicad_default";

pub fn is_kicad_default_net_class_name(name: Option<&str>) -> bool {
    match name {
        Some(name) if !name.is_empty() => {
            equals_ignore_case("default", name) || equals_ignore_case(KICAD_DSN_DEFAULT, name)
        }
        _ => false,
    }
}
