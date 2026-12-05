// ported from: io/kicad/KiCadProject.java

use serde_json::Value;

use super::board_json::KiCadBoardJson;

pub const DEFAULT_COPPER_EDGE_CLEARANCE_UM: f64 = 500.0;
pub const DEFAULT_HOLE_CLEARANCE_UM: f64 = 250.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KiCadProject {
    pub source_name: String,
    pub min_track_width_um: Option<f64>,
    pub min_connection_width_um: Option<f64>,
    pub copper_edge_clearance_um: Option<f64>,
    pub hole_clearance_um: Option<f64>,
    pub min_clearance_um: Option<f64>,
    pub min_via_diameter_um: Option<f64>,
    pub min_through_hole_diameter_um: Option<f64>,
    pub net_classes: Vec<ProjectNetClass>,
    pub net_class_assignments: Vec<(String, String)>,
    pub net_class_patterns: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectNetClass {
    pub name: String,
    pub clearance_mm: Option<f64>,
    pub track_width_mm: Option<f64>,
    pub via_diameter_mm: Option<f64>,
    pub via_drill_mm: Option<f64>,
    pub nets: Vec<String>,
}

impl KiCadProject {
    pub fn from_board_setup(source_name: &str, min_track_width_um: Option<f64>) -> KiCadProject {
        KiCadProject {
            source_name: source_name.to_string(),
            min_track_width_um,
            ..KiCadProject::default()
        }
    }

    pub fn parse(text: &str, source_name: &str) -> Result<KiCadProject, String> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| format!("not a KiCad project file: {e}"))?;

        if !root.is_object() {
            return Err("not a KiCad project file: no JSON object".to_string());
        }

        let rules = root.pointer("/board/design_settings/rules");
        let rule = |name: &str| rules.and_then(|r| r.get(name)).and_then(Value::as_f64);
        let settings = root.get("net_settings");

        Ok(KiCadProject {
            source_name: source_name.to_string(),
            min_track_width_um: positive_um(rule("min_track_width")),
            min_connection_width_um: positive_um(rule("min_connection")),
            copper_edge_clearance_um: non_negative_um(rule("min_copper_edge_clearance")),
            hole_clearance_um: non_negative_um(rule("min_hole_clearance")),
            min_clearance_um: positive_um(rule("min_clearance")),
            min_via_diameter_um: positive_um(rule("min_via_diameter")),
            min_through_hole_diameter_um: positive_um(rule("min_through_hole_diameter")),
            net_classes: settings
                .and_then(|s| s.get("classes"))
                .and_then(Value::as_array)
                .map(|classes| classes.iter().map(net_class).collect())
                .unwrap_or_default(),
            net_class_assignments: settings
                .and_then(|s| s.get("netclass_assignments"))
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(net, class)| Some((net.clone(), first_class(class)?)))
                        .collect()
                })
                .unwrap_or_default(),
            net_class_patterns: settings
                .and_then(|s| s.get("netclass_patterns"))
                .and_then(Value::as_array)
                .map(|patterns| {
                    patterns
                        .iter()
                        .filter_map(|p| {
                            Some((
                                p.get("pattern")?.as_str()?.to_string(),
                                p.get("netclass")?.as_str()?.to_string(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    pub fn narrowest_trace_width_um(&self) -> Option<f64> {
        match (self.min_track_width_um, self.min_connection_width_um) {
            (Some(track), Some(connection)) => Some(track.max(connection)),
            (track, connection) => track.or(connection),
        }
    }

    pub fn copper_edge_clearance_um(&self) -> f64 {
        self.copper_edge_clearance_um
            .unwrap_or(DEFAULT_COPPER_EDGE_CLEARANCE_UM)
    }

    pub fn hole_clearance_um(&self) -> f64 {
        self.hole_clearance_um.unwrap_or(DEFAULT_HOLE_CLEARANCE_UM)
    }

    pub fn apply(&self, json: &mut KiCadBoardJson) {
        let mm = |um: Option<f64>| um.map_or(0.0, |v| v / 1000.0);
        let min_width = mm(self.narrowest_trace_width_um());
        let min_clearance = mm(self.min_clearance_um);
        let min_via = mm(self.min_via_diameter_um);
        let min_drill = mm(self.min_through_hole_diameter_um);

        json.min_track_width = self.narrowest_trace_width_um().map(|um| um / 1000.0);

        for class in &mut json.net_classes {
            class.trace_width = class.trace_width.max(min_width);
            class.clearance = class.clearance.max(min_clearance);
            class.via_diameter = class.via_diameter.max(min_via);
            class.via_drill = class.via_drill.max(min_drill);
        }

        if let Some(outline) = &mut json.outline {
            outline.clearance = self.copper_edge_clearance_um() / 1000.0;
        }
    }

    pub fn class_of_net(&self, net: &str) -> Option<&str> {
        if let Some((_, class)) = self.net_class_assignments.iter().find(|(n, _)| n == net) {
            return Some(class);
        }

        if let Some(class) = self
            .net_classes
            .iter()
            .find(|c| c.nets.iter().any(|n| n == net))
        {
            return Some(&class.name);
        }

        self.net_class_patterns
            .iter()
            .find(|(pattern, _)| wildcard_match(pattern, net))
            .map(|(_, class)| class.as_str())
    }
}

fn net_class(value: &Value) -> ProjectNetClass {
    let number = |name: &str| value.get(name).and_then(Value::as_f64).filter(|v| *v > 0.0);

    ProjectNetClass {
        name: value
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Default")
            .to_string(),
        clearance_mm: number("clearance"),
        track_width_mm: number("track_width"),
        via_diameter_mm: number("via_diameter"),
        via_drill_mm: number("via_drill"),
        nets: value
            .get("nets")
            .and_then(Value::as_array)
            .map(|nets| {
                nets.iter()
                    .filter_map(|n| n.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn first_class(value: &Value) -> Option<String> {
    match value {
        Value::String(class) => Some(class.clone()),
        Value::Array(classes) => classes.first()?.as_str().map(str::to_string),
        _ => None,
    }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;

    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }

    pattern[p..].iter().all(|c| *c == '*')
}

fn non_negative_um(value: Option<f64>) -> Option<f64> {
    value.map(|v| v * 1000.0).filter(|v| *v >= 0.0)
}

fn positive_um(value: Option<f64>) -> Option<f64> {
    value.map(|v| v * 1000.0).filter(|v| *v > 0.0)
}
