// ported from: io/specctra/parser/Shape.java

use oxitrace_board::library::PadOval;
use oxitrace_geometry::java::round_i32;
use std::sync::Arc;

use oxitrace_geometry::{
    Area, Circle as BoardCircle, FloatPoint, IntBox, IntPoint, Point, Polygon as BoardPolygon,
    PolygonShape, PolylineArea, PolylineShape, Shape as BoardShape, Simplex, TileShape,
};

use crate::DsnError;
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::read_string_scope;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::scope_keyword::skip_scope;

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub no: i32,
    pub is_signal: bool,
    pub net_names: Vec<String>,
    pub z_mm: Option<f64>,
}

impl Layer {
    pub fn new(name: &str, no: i32, is_signal: bool) -> Layer {
        Layer {
            name: name.to_string(),
            no,
            is_signal,
            net_names: Vec::new(),
            z_mm: None,
        }
    }

    pub fn pcb() -> Arc<Layer> {
        Arc::new(Layer::new("pcb", -1, false))
    }

    pub fn signal() -> Arc<Layer> {
        Arc::new(Layer::new("signal", -1, true))
    }

    pub fn is_pcb_layer(&self) -> bool {
        self.no == -1 && !self.is_signal
    }

    pub fn is_signal_layer(&self) -> bool {
        self.no == -1 && self.is_signal
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerStructure {
    pub layers: Vec<Arc<Layer>>,
}

impl LayerStructure {
    pub fn new(layers: Vec<Arc<Layer>>) -> LayerStructure {
        LayerStructure { layers }
    }

    pub fn get_no(&self, name: &str) -> i32 {
        if let Some(i) = self.layers.iter().position(|l| l.name == name) {
            return i as i32;
        }

        if name.contains("Top") {
            return 0;
        }

        if name.contains("Bottom") {
            return self.layers.len() as i32 - 1;
        }

        -1
    }

    pub fn signal_layer_count(&self) -> usize {
        self.layers.iter().filter(|l| l.is_signal).count()
    }

    pub fn contains_plane(&self, net_name: &str) -> bool {
        self.layers
            .iter()
            .any(|l| !l.is_signal && l.net_names.iter().any(|n| n == net_name))
    }

    fn layer(&self, index: i32) -> Option<Arc<Layer>> {
        usize::try_from(index)
            .ok()
            .and_then(|i| self.layers.get(i))
            .cloned()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rectangle {
    pub layer: Arc<Layer>,
    pub coor: [f64; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Polygon {
    pub layer: Arc<Layer>,
    pub coor: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Circle {
    pub layer: Arc<Layer>,
    pub coor: [f64; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolygonPath {
    pub layer: Arc<Layer>,
    pub width: f64,
    pub coordinate_arr: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PolylinePath {
    pub layer: Option<Arc<Layer>>,
    pub width: f64,
    pub coordinate_arr: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rectangle(Rectangle),
    Polygon(Polygon),
    Circle(Circle),
    PolygonPath(PolygonPath),
    PolylinePath(PolylinePath),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadAreaScopeResult {
    pub area_name: Option<String>,
    pub shape_list: Vec<Option<Shape>>,
    pub clearance_class_name: Option<String>,
}

fn get_layer(layer_structure: Option<&LayerStructure>, layer_name: &str) -> Option<Arc<Layer>> {
    if layer_name == Keyword::PcbScope.name() {
        return Some(Layer::pcb());
    }

    if layer_name == Keyword::Signal.name() {
        return Some(Layer::signal());
    }

    let layer_structure = layer_structure?;

    layer_structure.layer(layer_structure.get_no(layer_name))
}

fn find_layer_by_exact_name(
    layer_structure: Option<&LayerStructure>,
    layer_name: &str,
) -> Option<Arc<Layer>> {
    layer_structure?
        .layers
        .iter()
        .find(|l| l.name == layer_name)
        .cloned()
}

fn numbers(tokens: &[Token]) -> Option<Vec<f64>> {
    tokens.iter().map(Token::number).collect()
}

fn read_until_closed_bracket(
    lexer: &mut Lexer,
    skip_sub_scopes: bool,
) -> Result<Vec<Token>, DsnError> {
    let mut tokens = Vec::new();

    loop {
        let mut next_token = lexer.next_token()?;

        if skip_sub_scopes && next_token.is(Keyword::OpenBracket) {
            skip_scope(lexer);
            next_token = lexer.next_token()?;
        }

        if next_token.is(Keyword::ClosedBracket) {
            return Ok(tokens);
        }

        let eof = next_token == Token::Eof;
        tokens.push(next_token);

        if eof {
            return Ok(tokens);
        }
    }
}

impl Shape {
    pub fn layer(&self) -> Option<&Arc<Layer>> {
        match self {
            Shape::Rectangle(s) => Some(&s.layer),
            Shape::Polygon(s) => Some(&s.layer),
            Shape::Circle(s) => Some(&s.layer),
            Shape::PolygonPath(s) => Some(&s.layer),
            Shape::PolylinePath(s) => s.layer.as_ref(),
        }
    }

    pub fn read_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<Shape>, DsnError> {
        let mut next_token = lexer.next_token()?;

        if next_token.is(Keyword::OpenBracket) {
            next_token = lexer.next_token()?;
        }

        Shape::read_scope_from_keyword(lexer, &next_token, layer_structure)
    }

    pub fn read_scope_from_keyword(
        lexer: &mut Lexer,
        keyword: &Token,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<Shape>, DsnError> {
        let Token::Keyword(keyword) = keyword else {
            skip_scope(lexer);

            return Ok(None);
        };

        match keyword {
            Keyword::Rectangle => {
                Ok(Shape::read_rectangle_scope(lexer, layer_structure)?.map(Shape::Rectangle))
            }
            Keyword::Polygon => {
                Ok(Shape::read_polygon_scope(lexer, layer_structure)?.map(Shape::Polygon))
            }
            Keyword::Circle => {
                Ok(Shape::read_circle_scope(lexer, layer_structure)?.map(Shape::Circle))
            }
            Keyword::PolygonPath => {
                Ok(Shape::read_polygon_path_scope(lexer, layer_structure)?.map(Shape::PolygonPath))
            }
            Keyword::PolylinePath => {
                Ok(Shape::read_polyline_path_scope(lexer, layer_structure)?
                    .map(Shape::PolylinePath))
            }
            _ => {
                skip_scope(lexer);

                Ok(None)
            }
        }
    }

    pub fn read_polyline_path_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<PolylinePath>, DsnError> {
        let layer_name = lexer.next_string();
        let layer = get_layer(layer_structure, &layer_name);
        let corner_list = read_until_closed_bracket(lexer, false)?;

        if corner_list.len() < 5 {
            return Ok(None);
        }

        let Some(values) = numbers(&corner_list) else {
            return Ok(None);
        };

        Ok(Some(PolylinePath {
            layer,
            width: values[0],
            coordinate_arr: values[1..].to_vec(),
        }))
    }

    pub fn read_area_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
        skip_window_scopes: bool,
    ) -> Result<Option<ReadAreaScopeResult>, DsnError> {
        let mut area_name = None;

        if let Token::Str(current_name) = lexer.next_token()? {
            lexer.set_scope_identifier(&current_name);

            if !current_name.is_empty() {
                area_name = Some(current_name);
            }
        }

        let current_shape = Shape::read_scope(lexer, layer_structure)?;
        let result_ok = current_shape.is_some();
        let mut shape_list = vec![current_shape];
        let mut clearance_class_name = None;
        let mut next_token = Token::Eof;

        loop {
            let prev_token = next_token;
            next_token = lexer.next_token()?;

            match &next_token {
                Token::Eof => return Ok(None),
                Token::Keyword(Keyword::ClosedBracket) => break,
                _ => {}
            }

            if !prev_token.is(Keyword::OpenBracket) {
                continue;
            }

            if next_token.is(Keyword::Window) && !skip_window_scopes {
                shape_list.push(Shape::read_scope(lexer, layer_structure)?);
                next_token = lexer.next_token()?;

                if !next_token.is(Keyword::ClosedBracket) {
                    return Ok(None);
                }
            } else if next_token.is(Keyword::ClearanceClass) {
                clearance_class_name = Some(read_string_scope(lexer)?);
            } else {
                skip_scope(lexer);
            }
        }

        if !result_ok {
            return Ok(None);
        }

        Ok(Some(ReadAreaScopeResult {
            area_name,
            shape_list,
            clearance_class_name,
        }))
    }

    pub fn read_rectangle_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<Rectangle>, DsnError> {
        let layer_name = lexer.next_string();
        let layer = get_layer(layer_structure, &layer_name)
            .or_else(|| get_layer(layer_structure, Keyword::Signal.name()));
        let mut coor = [0.0; 4];

        for value in &mut coor {
            let Some(number) = lexer.next_token()?.number() else {
                return Ok(None);
            };

            *value = number;
        }

        if !lexer.next_token()?.is(Keyword::ClosedBracket) {
            return Ok(None);
        }

        Ok(layer.map(|layer| Rectangle { layer, coor }))
    }

    pub fn read_polygon_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<Polygon>, DsnError> {
        let mut polygon_layer = None;
        let mut layer_ok = true;
        let next_token = lexer.next_token()?;

        match &next_token {
            Token::Keyword(keyword @ (Keyword::PcbScope | Keyword::Signal)) => {
                let text = lexer.yytext();
                let named_layer = if keyword.name() == text {
                    None
                } else {
                    find_layer_by_exact_name(layer_structure, &text)
                };

                polygon_layer = Some(named_layer.unwrap_or_else(|| {
                    if *keyword == Keyword::PcbScope {
                        Layer::pcb()
                    } else {
                        Layer::signal()
                    }
                }));
            }
            _ => {
                let Some(layer_structure) = layer_structure else {
                    return Ok(None);
                };

                let Token::Str(name) = &next_token else {
                    return Ok(None);
                };

                match layer_structure.layer(layer_structure.get_no(name)) {
                    Some(layer) => polygon_layer = Some(layer),
                    None => layer_ok = false,
                }
            }
        }

        lexer.next_token()?;
        let mut coor_list = Vec::new();

        loop {
            let mut next_token = lexer.next_token()?;

            if next_token == Token::Eof {
                return Ok(None);
            }

            if next_token.is(Keyword::OpenBracket) {
                skip_scope(lexer);
                next_token = lexer.next_token()?;
            }

            if next_token.is(Keyword::ClosedBracket) {
                break;
            }

            coor_list.push(next_token);
        }

        if !layer_ok {
            return Ok(None);
        }

        let (Some(layer), Some(coor)) = (polygon_layer, numbers(&coor_list)) else {
            return Ok(None);
        };

        Ok(Some(Polygon { layer, coor }))
    }

    pub fn read_circle_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<Circle>, DsnError> {
        let layer_name = lexer.next_string();
        let layer = get_layer(layer_structure, &layer_name);
        let mut coor = [0.0; 3];
        let mut current_index = 0;

        loop {
            let next_token = lexer.next_token()?;

            if next_token.is(Keyword::ClosedBracket) {
                break;
            }

            if current_index > 2 {
                return Ok(None);
            }

            let Some(number) = next_token.number() else {
                return Ok(None);
            };

            coor[current_index] = number;
            current_index += 1;
        }

        Ok(layer.map(|layer| Circle { layer, coor }))
    }

    pub fn read_polygon_path_scope(
        lexer: &mut Lexer,
        layer_structure: Option<&LayerStructure>,
    ) -> Result<Option<PolygonPath>, DsnError> {
        let layer_name = lexer.next_string();
        let layer = get_layer(layer_structure, &layer_name);
        let corner_list = read_until_closed_bracket(lexer, true)?;

        if corner_list.len() < 5 {
            return Ok(None);
        }

        let Some(layer) = layer else {
            return Ok(None);
        };

        let Some(values) = numbers(&corner_list) else {
            return Ok(None);
        };

        Ok(Some(PolygonPath {
            layer,
            width: values[0],
            coordinate_arr: values[1..].to_vec(),
        }))
    }

    pub fn transform_to_board(&self, transform: &CoordinateTransform) -> Option<BoardShape> {
        match self {
            Shape::Rectangle(r) => Some(r.transform_to_board(transform)),
            Shape::Polygon(p) => Some(p.transform_to_board(transform)),
            Shape::Circle(c) => Some(c.transform_to_board(transform)),
            Shape::PolygonPath(p) => Some(p.transform_to_board(transform, false)),
            Shape::PolylinePath(_) => None,
        }
    }

    pub fn transform_to_board_rel(&self, transform: &CoordinateTransform) -> Option<BoardShape> {
        match self {
            Shape::Rectangle(r) => Some(r.transform_to_board_rel(transform)),
            Shape::Polygon(p) => Some(p.transform_to_board_rel(transform)),
            Shape::Circle(c) => Some(c.transform_to_board_rel(transform)),
            Shape::PolygonPath(p) => Some(p.transform_to_board(transform, true)),
            Shape::PolylinePath(_) => None,
        }
    }

    pub fn bounding_box(&self) -> Option<Rectangle> {
        match self {
            Shape::Rectangle(r) => Some(r.clone()),
            Shape::Polygon(p) => Some(p.bounding_box()),
            Shape::Circle(c) => Some(c.bounding_box()),
            Shape::PolygonPath(p) => Some(p.bounding_box()),
            Shape::PolylinePath(_) => None,
        }
    }

    pub fn transform_area_to_board(
        area: &[Option<Shape>],
        transform: &CoordinateTransform,
    ) -> Result<Option<Area>, DsnError> {
        transform_area(area, |s| s.transform_to_board(transform))
    }

    pub fn transform_area_to_board_rel(
        area: &[Option<Shape>],
        transform: &CoordinateTransform,
    ) -> Result<Option<Area>, DsnError> {
        transform_area(area, |s| s.transform_to_board_rel(transform))
    }
}

fn transform_area(
    area: &[Option<Shape>],
    transform: impl Fn(&Shape) -> Option<BoardShape>,
) -> Result<Option<Area>, DsnError> {
    let Some((boundary, holes)) = area.split_first() else {
        return Ok(None);
    };

    let Some(boundary_shape) = transform(boundary.as_ref().ok_or(DsnError::NullShape)?) else {
        return Ok(None);
    };

    if holes.is_empty() {
        return Ok(Some(Area::Shape(boundary_shape)));
    }

    let Some(border) = boundary_shape.polyline_shape() else {
        return Ok(None);
    };

    let mut hole_shapes: Vec<PolylineShape> = Vec::with_capacity(holes.len());

    for hole in holes {
        let hole_shape = transform(hole.as_ref().ok_or(DsnError::NullShape)?);

        let Some(hole_shape) = hole_shape.and_then(|s| s.polyline_shape()) else {
            return Ok(None);
        };

        hole_shapes.push(hole_shape);
    }

    Ok(Some(Area::Polyline(PolylineArea::new(border, hole_shapes))))
}

impl Rectangle {
    pub fn union(&self, other: &Rectangle) -> Rectangle {
        Rectangle {
            layer: self.layer.clone(),
            coor: [
                self.coor[0].min(other.coor[0]),
                self.coor[1].min(other.coor[1]),
                self.coor[2].max(other.coor[2]),
                self.coor[3].max(other.coor[3]),
            ],
        }
    }

    fn transform_to_board_rel(&self, transform: &CoordinateTransform) -> BoardShape {
        let c = self.coor.map(|v| round_i32(transform.dsn_to_board(v)));
        let result = if c[1] <= c[3] {
            IntBox::new(c[0], c[1], c[2], c[3])
        } else {
            IntBox::new(c[0], c[3], c[2], c[1])
        };

        BoardShape::Tile(TileShape::Box(result))
    }

    fn transform_to_board(&self, transform: &CoordinateTransform) -> BoardShape {
        let lower_left = transform.dsn_to_board_point([
            self.coor[0].min(self.coor[2]),
            self.coor[1].min(self.coor[3]),
        ]);
        let upper_right = transform.dsn_to_board_point([
            self.coor[0].max(self.coor[2]),
            self.coor[1].max(self.coor[3]),
        ]);

        BoardShape::Tile(TileShape::Box(IntBox::from_corners(
            lower_left.round(),
            upper_right.round(),
        )))
    }
}

fn polygon_shape(corners: Vec<Point>) -> BoardShape {
    BoardShape::Polygon(PolygonShape::new(&BoardPolygon::new(
        &BoardPolygon::without_spikes(&corners),
    )))
}

impl Polygon {
    fn transform_to_board(&self, transform: &CoordinateTransform) -> BoardShape {
        let corners = self
            .coor
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Point::Int(transform.dsn_to_board_point([c[0], c[1]]).round()))
            .collect();

        polygon_shape(corners)
    }

    fn transform_to_board_rel(&self, transform: &CoordinateTransform) -> BoardShape {
        if self.coor.len() < 2 {
            return BoardShape::Tile(TileShape::Simplex(Simplex::empty()));
        }

        let corners = self
            .coor
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                Point::Int(IntPoint::new(
                    round_i32(transform.dsn_to_board(c[0])),
                    round_i32(transform.dsn_to_board(c[1])),
                ))
            })
            .collect();

        polygon_shape(corners)
    }

    fn bounding_box(&self) -> Rectangle {
        let mut bounds = [
            f64::from(i32::MAX),
            f64::from(i32::MAX),
            f64::from(i32::MIN),
            f64::from(i32::MIN),
        ];

        for (i, &v) in self.coor.iter().enumerate() {
            let axis = i % 2;
            bounds[axis] = bounds[axis].min(v);
            bounds[axis + 2] = bounds[axis + 2].max(v);
        }

        Rectangle {
            layer: self.layer.clone(),
            coor: bounds,
        }
    }
}

impl Circle {
    fn transform_to_board(&self, transform: &CoordinateTransform) -> BoardShape {
        let center = transform
            .dsn_to_board_point([self.coor[1], self.coor[2]])
            .round();
        let radius = round_i32(transform.dsn_to_board(self.coor[0]) / 2.0);

        BoardShape::Circle(BoardCircle::new(center, radius))
    }

    fn transform_to_board_rel(&self, transform: &CoordinateTransform) -> BoardShape {
        let radius = round_i32(transform.dsn_to_board(self.coor[0]) / 2.0);
        let x = round_i32(transform.dsn_to_board(self.coor[1]));
        let y = round_i32(transform.dsn_to_board(self.coor[2]));

        BoardShape::Circle(BoardCircle::new(IntPoint::new(x, y), radius))
    }

    fn bounding_box(&self) -> Rectangle {
        let [r, x, y] = self.coor;

        Rectangle {
            layer: self.layer.clone(),
            coor: [x - r, y - r, x + r, y + r],
        }
    }
}

impl PolygonPath {
    fn transform_to_board(&self, transform: &CoordinateTransform, relative: bool) -> BoardShape {
        let corners: Vec<FloatPoint> = self
            .coordinate_arr
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if relative {
                    transform.dsn_to_board_rel([c[0], c[1]])
                } else {
                    transform.dsn_to_board_point([c[0], c[1]])
                }
            })
            .collect();
        let offset = transform.dsn_to_board(self.width) / 2.0;

        if corners.len() <= 2 {
            return BoardShape::Tile(TileShape::Octagon(
                FloatPoint::bounding_octagon(&corners).enlarge(offset),
            ));
        }

        let rounded: Vec<Point> = corners.iter().map(|c| Point::Int(c.round())).collect();
        let result = BoardShape::Polygon(PolygonShape::from_corners(&rounded));

        if offset > 0.0 {
            return BoardShape::Tile(result.bounding_tile().enlarge(offset));
        }

        result
    }

    fn bounding_box(&self) -> Rectangle {
        let offset = self.width / 2.0;
        let mut bounds = [
            f64::from(i32::MAX),
            f64::from(i32::MAX),
            f64::from(i32::MIN),
            f64::from(i32::MIN),
        ];

        for (i, &v) in self.coordinate_arr.iter().enumerate() {
            if i % 2 == 0 {
                bounds[0] = bounds[0].min(v - offset);
                bounds[2] = bounds[2].max(v) + offset;
            } else {
                bounds[1] = bounds[1].min(v - offset);
                bounds[3] = bounds[3].max(v + offset);
            }
        }

        Rectangle {
            layer: self.layer.clone(),
            coor: bounds,
        }
    }
}

impl PolygonPath {
    pub fn pad_oval_rel(&self, transform: &CoordinateTransform) -> Option<PadOval> {
        let corner_count = self.coordinate_arr.len() / 2;
        let radius = transform.dsn_to_board(self.width) / 2.0;

        if !(1..=2).contains(&corner_count)
            || radius.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater)
        {
            return None;
        }

        let c = &self.coordinate_arr;
        let start = transform.dsn_to_board_rel([c[0], c[1]]);
        let end = transform.dsn_to_board_rel([c[2 * corner_count - 2], c[2 * corner_count - 1]]);

        Some(PadOval { start, end, radius })
    }
}

fn write_coordinates(file: &mut IndentFileWriter, coor: &[f64], integer: bool) {
    for value in coor {
        file.write(" ");
        write_number(file, *value, integer);
    }
}

fn write_number(file: &mut IndentFileWriter, value: f64, integer: bool) {
    if integer {
        file.write(&round_i32(value).to_string());
    } else {
        file.write(&java_double::to_string(value));
    }
}

fn write_corner_lines(file: &mut IndentFileWriter, coor: &[f64], integer: bool) {
    for [x, y] in coor.as_chunks::<2>().0 {
        file.new_line();
        write_number(file, *x, integer);
        file.write(" ");
        write_number(file, *y, integer);
    }
}

impl Shape {
    pub fn write_scope(&self, file: &mut IndentFileWriter, identifier: &IdentifierType) {
        self.write(file, identifier, false);
    }

    pub fn write_scope_int(&self, file: &mut IndentFileWriter, identifier: &IdentifierType) {
        self.write(file, identifier, true);
    }

    pub fn write_hole_scope(&self, file: &mut IndentFileWriter, identifier: &IdentifierType) {
        file.start_scope();
        file.write("window");
        self.write_scope(file, identifier);
        file.end_scope();
    }

    fn write(&self, file: &mut IndentFileWriter, identifier: &IdentifierType, integer: bool) {
        match self {
            Shape::Rectangle(r) => {
                file.new_line();
                file.write("(rect ");
                identifier.write(&r.layer.name, file);
                write_coordinates(file, &r.coor, integer);
                file.write(")");
            }
            Shape::Circle(c) => {
                file.new_line();
                file.write("(circle ");
                identifier.write(&c.layer.name, file);
                write_coordinates(file, &c.coor, integer);
                file.write(")");
            }
            Shape::Polygon(p) => {
                file.start_scope();
                file.write("polygon ");
                identifier.write(&p.layer.name, file);
                file.write(" 0");
                write_corner_lines(file, &p.coor, integer);
                file.end_scope();
            }
            Shape::PolygonPath(p) => {
                file.start_scope();
                file.write("path ");
                identifier.write(&p.layer.name, file);
                file.write(" ");
                file.write(&java_double::to_string(p.width));
                write_corner_lines(file, &p.coordinate_arr, integer);
                file.end_scope();
            }
            Shape::PolylinePath(p) => {
                file.start_scope();
                file.write("polyline_path ");
                identifier.write(p.layer.as_ref().map_or("", |l| l.name.as_str()), file);
                file.write(" ");
                file.write(&java_double::to_string(p.width));

                for line in p.coordinate_arr.as_chunks::<4>().0 {
                    file.new_line();

                    for value in line {
                        write_number(file, *value, integer);
                        file.write(" ");
                    }
                }

                file.end_scope();
            }
        }
    }
}
