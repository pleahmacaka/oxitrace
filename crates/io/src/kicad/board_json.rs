// ported from: io/kicad/KiCadBoardJson.java

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct KiCadBoardJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_cad: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub resolution: f64,
    pub layers: Vec<LayerJson>,
    pub net_classes: Vec<NetClassJson>,
    pub nets: Vec<NetJson>,
    pub clearance_rules: Vec<CustomClearanceRuleJson>,
    pub components: Vec<ComponentJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<OutlineJson>,
    pub traces: Vec<TraceJson>,
    pub vias: Vec<ViaJson>,
    pub conduction_areas: Vec<ConductionAreaJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_track_width: Option<f64>,
}

impl Default for KiCadBoardJson {
    fn default() -> Self {
        KiCadBoardJson {
            design_name: None,
            host_cad: None,
            host_version: None,
            unit: Some("MM".to_string()),
            resolution: 1.0,
            layers: Vec::new(),
            net_classes: Vec::new(),
            nets: Vec::new(),
            clearance_rules: Vec::new(),
            components: Vec::new(),
            outline: Some(OutlineJson::default()),
            traces: Vec::new(),
            vias: Vec::new(),
            conduction_areas: Vec::new(),
            min_track_width: None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LayerJson {
    pub index: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub layer_type: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetClassJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub clearance: f64,
    pub trace_width: f64,
    pub via_diameter: f64,
    pub via_drill: f64,
    pub net_names: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetJson {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    pub contains_plane: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomClearanceRuleJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_a: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_b: Option<String>,
    pub clearance: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ComponentJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footprint: Option<String>,
    pub position: Point2D,
    pub rotation: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    pub pads: Vec<PadJson>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PadJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    pub size: Point2D,
    pub offset: Point2D,
    #[serde(skip_serializing_if = "is_zero")]
    pub rotation: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Point2D>,
    pub drill: f64,
    pub layers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub primitives: Vec<Vec<Point2D>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OutlineJson {
    pub corners: Vec<Point2D>,
    pub clearance: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TraceJson {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_name: Option<String>,
    pub width: f64,
    pub layer_index: i32,
    pub points: Vec<Point2D>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViaJson {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_name: Option<String>,
    pub position: Point2D,
    pub diameter: f64,
    pub drill: f64,
    pub start_layer_index: i32,
    pub end_layer_index: i32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConductionAreaJson {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_name: Option<String>,
    pub layer_index: i32,
    pub is_obstacle: bool,
    pub polygon: Vec<Point2D>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
}

impl Point2D {
    pub fn new(x: f64, y: f64) -> Point2D {
        Point2D { x, y }
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}
