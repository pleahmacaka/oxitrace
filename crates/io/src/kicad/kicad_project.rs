// ported from: io/kicad/KiCadProject.java

use std::path::Path;

use serde_json::Value;

use super::board_json::KiCadBoardJson;
use super::sexpr::SexprNode;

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

    pub fn with_custom_rules_from(mut self, path: &Path) -> Result<KiCadProject, String> {
        if let Ok(text) = std::fs::read_to_string(path) {
            self.add_custom_rules(&text)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }

        Ok(self)
    }

    pub fn add_custom_rules(&mut self, text: &str) -> Result<(), String> {
        let text: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let root = SexprNode::parse(&format!("(rules {text})"))?;

        for rule in root.children_named("rule") {
            if rule.child("layer").is_some() {
                continue;
            }

            let scope = match rule.child("condition") {
                None => Some(None),
                Some(condition) => net_class_condition(condition.atom(0)).map(Some),
            };
            let Some(scope) = scope else {
                continue;
            };

            for constraint in rule.children_named("constraint") {
                let Some(min_um) = constraint.child("min").and_then(|m| length_um(m.atom(0)))
                else {
                    continue;
                };

                self.apply_constraint(constraint.atom(0), min_um, scope.as_deref());
            }
        }

        Ok(())
    }

    fn apply_constraint(&mut self, kind: &str, min_um: f64, class: Option<&str>) {
        let raise = |field: &mut Option<f64>, value: f64| {
            *field = Some(field.map_or(value, |v| v.max(value)));
        };

        match class {
            Some(name) => {
                let Some(class) = self.net_classes.iter_mut().find(|c| c.name == name) else {
                    return;
                };

                match kind {
                    "clearance" => raise(&mut class.clearance_mm, min_um / 1000.0),
                    "track_width" => raise(&mut class.track_width_mm, min_um / 1000.0),
                    "via_diameter" => raise(&mut class.via_diameter_mm, min_um / 1000.0),
                    "hole_size" => raise(&mut class.via_drill_mm, min_um / 1000.0),
                    _ => {}
                }
            }
            None => match kind {
                "clearance" => raise(&mut self.min_clearance_um, min_um),
                "track_width" => raise(&mut self.min_track_width_um, min_um),
                "edge_clearance" => raise(&mut self.copper_edge_clearance_um, min_um),
                "hole_clearance" => raise(&mut self.hole_clearance_um, min_um),
                "via_diameter" => raise(&mut self.min_via_diameter_um, min_um),
                "hole_size" => raise(&mut self.min_through_hole_diameter_um, min_um),
                _ => {}
            },
        }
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

fn net_class_condition(condition: &str) -> Option<String> {
    let mut classes = condition.split("||").map(|term| {
        let term = term.trim();
        let name = term
            .strip_prefix("A.NetClass ==")
            .or_else(|| term.strip_prefix("B.NetClass =="))
            .map(str::trim)
            .or_else(|| {
                term.strip_prefix("A.hasNetclass(")
                    .or_else(|| term.strip_prefix("B.hasNetclass("))
                    .and_then(|rest| rest.strip_suffix(')'))
            })?;

        name.trim()
            .strip_prefix('\'')?
            .strip_suffix('\'')
            .map(str::to_string)
    });
    let first = classes.next()??;

    classes
        .all(|other| other.as_deref() == Some(first.as_str()))
        .then_some(first)
}

fn length_um(text: &str) -> Option<f64> {
    let (number, scale) = if let Some(n) = text.strip_suffix("mm") {
        (n, 1000.0)
    } else if let Some(n) = text.strip_suffix("mil") {
        (n, 25.4)
    } else if let Some(n) = text.strip_suffix("um") {
        (n, 1.0)
    } else if let Some(n) = text.strip_suffix("in") {
        (n, 25_400.0)
    } else {
        (text, 1000.0)
    };

    number.trim().parse::<f64>().ok().map(|v| v * scale)
}

fn non_negative_um(value: Option<f64>) -> Option<f64> {
    value.map(|v| v * 1000.0).filter(|v| *v >= 0.0)
}

fn positive_um(value: Option<f64>) -> Option<f64> {
    value.map(|v| v * 1000.0).filter(|v| *v > 0.0)
}
