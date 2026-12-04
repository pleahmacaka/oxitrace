// ported from: io/specctra/parser/ReadScopeParameter.java

use indexmap::{IndexMap, IndexSet};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::rules::{BoardRules, ItemClass};
use oxitrace_board::state::Communication;
use oxitrace_board::structure::{AngleRestriction, LayerStructure as BoardLayerStructure, Unit};
use oxitrace_geometry::{IntBox, PolylineShape};

use crate::autoroute_settings::AutorouteSettings;
use crate::component_placement::ComponentPlacement;
use crate::coordinate_transform::CoordinateTransform;
use crate::lexer::Lexer;
use crate::net_list::NetList;
use crate::parser::ParserInfo;
use crate::part_library::{LogicalPart, LogicalPartMapping};
use crate::shape::{LayerStructure, ReadAreaScopeResult};

pub struct PlaneInfo {
    pub area: ReadAreaScopeResult,
    pub net_name: String,
}

pub struct ReadScopeParameter {
    pub lexer: Lexer,
    pub netlist: NetList,
    pub warnings: Vec<String>,
    pub plane_list: Vec<PlaneInfo>,
    pub polygon_wire_nets_by_layer: IndexMap<String, IndexSet<String>>,
    pub planes_with_inherited_clearance: Vec<i32>,
    pub placement_list: Vec<ComponentPlacement>,
    pub via_padstack_names: Option<Vec<String>>,
    pub via_at_smd_allowed: bool,
    pub snap_angle: AngleRestriction,
    pub logical_part_mappings: Vec<LogicalPartMapping>,
    pub logical_parts: Vec<LogicalPart>,
    pub parser: ParserInfo,
    pub board_parser: Option<ParserInfo>,
    pub board_outline_ok: bool,
    pub coordinate_transform: CoordinateTransform,
    pub layer_structure: Option<LayerStructure>,
    pub autoroute_settings: Option<AutorouteSettings>,
    pub unit: Unit,
    pub resolution: i32,
    pub canonical_placement_order: bool,
    pub board: Option<BasicBoard>,
}

impl ReadScopeParameter {
    pub fn new(lexer: Lexer, canonical_placement_order: bool) -> ReadScopeParameter {
        ReadScopeParameter {
            lexer,
            netlist: NetList::default(),
            warnings: Vec::new(),
            plane_list: Vec::new(),
            polygon_wire_nets_by_layer: IndexMap::new(),
            planes_with_inherited_clearance: Vec::new(),
            placement_list: Vec::new(),
            via_padstack_names: None,
            via_at_smd_allowed: false,
            snap_angle: AngleRestriction::FortyfiveDegree,
            logical_part_mappings: Vec::new(),
            logical_parts: Vec::new(),
            parser: ParserInfo::default(),
            board_parser: None,
            board_outline_ok: true,
            coordinate_transform: CoordinateTransform::new(1.0, 0.0, 0.0),
            layer_structure: None,
            autoroute_settings: None,
            unit: Unit::Mil,
            resolution: 100,
            canonical_placement_order,
            board: None,
        }
    }

    pub fn create_board(
        &mut self,
        bounding_box: IntBox,
        layer_structure: BoardLayerStructure,
        outline_shapes: Vec<PolylineShape>,
        outline_clearance_class_name: Option<&str>,
        mut rules: BoardRules,
        communication: Communication,
    ) {
        let outline_clearance_no = match outline_clearance_class_name {
            Some(name) => rules.clearance_matrix.get_no(name).unwrap_or(0),
            None => {
                let class = rules.default_net_class();

                rules
                    .net_classes
                    .get(class)
                    .default_item_clearance_classes
                    .get(ItemClass::Area)
                    .max(0) as usize
            }
        };

        self.board = Some(BasicBoard::new(
            bounding_box,
            layer_structure,
            outline_shapes,
            outline_clearance_no,
            rules,
            communication,
        ));
    }
}
