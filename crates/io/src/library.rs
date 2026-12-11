// ported from: io/specctra/parser/Library.java

use std::sync::Arc;

use oxitrace_board::library::{
    ConvexShape, Keepout, PackageParts, PackagePin, Packages, PadOval, Padstack, Padstacks,
};
use oxitrace_board::structure::Unit;
use oxitrace_geometry::{Point, Shape as BoardShape, TileShape};

use crate::DsnError;
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::{read_on_off_scope, strip_dot_digits};
use crate::java_double;
use crate::keyword::Keyword;
use crate::kicad_round_rect_pad;
use crate::lexer::{Lexer, Token};
use crate::package::{self, Package};
use crate::read_scope_parameter::ReadScopeParameter;
use crate::scope_keyword::skip_scope;
use crate::shape::{LayerStructure, ReadAreaScopeResult, Shape};
use crate::write_scope_parameter::WriteScopeParameter;

type Piece = (ConvexShape, Option<PadOval>);

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let Some(board) = p.board.as_mut() else {
        return Ok(false);
    };
    Arc::make_mut(&mut board.library).padstacks =
        Some(Padstacks::new(board.layer_count() as usize));

    let kicad_unit = p
        .parser
        .host_cad
        .as_deref()
        .is_some_and(|h| h.to_lowercase().contains("kicad"))
        .then_some(p.unit);
    let layer_structure = p.layer_structure.as_ref().expect("layer structure");
    let mut package_list = Vec::new();
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = p.lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        if next_token.is(Keyword::Padstack) {
            if !read_padstack_scope(
                &mut p.lexer,
                layer_structure,
                &p.coordinate_transform,
                Arc::make_mut(&mut board.library)
                    .padstacks
                    .as_mut()
                    .expect("padstacks created"),
                kicad_unit,
            )? {
                return Ok(false);
            }
        } else if next_token.is(Keyword::Image) {
            let Some(current_package) = package::read_scope(&mut p.lexer, Some(layer_structure))?
            else {
                return Ok(false);
            };
            package_list.push(current_package);
        } else {
            skip_scope(&mut p.lexer);
        }
    }

    Arc::make_mut(&mut board.library).packages = Some(Packages::new());

    for current_package in package_list {
        let Some(parts) = package_parts(
            &current_package,
            board.library.padstacks.as_ref().expect("padstacks created"),
            &p.coordinate_transform,
        )?
        else {
            return Ok(false);
        };
        let name = current_package.name.clone();
        Arc::make_mut(&mut board.library)
            .packages
            .as_mut()
            .expect("packages created")
            .add(name, parts);
    }

    Ok(true)
}

fn package_parts(
    current_package: &Package,
    padstacks: &Padstacks,
    transform: &CoordinateTransform,
) -> Result<Option<PackageParts>, DsnError> {
    let mut pins = Vec::with_capacity(current_package.pin_info_arr.len());

    for pin_info in &current_package.pin_info_arr {
        let exact_rel = transform.dsn_to_board_rel(pin_info.rel_coor);
        let board_padstack = padstacks
            .get_by_name(&pin_info.padstack_name)
            .or_else(|| padstacks.get_by_name(&strip_dot_digits(&pin_info.padstack_name)));
        let Some(board_padstack) = board_padstack else {
            return Ok(None);
        };
        pins.push(PackagePin::new(
            pin_info.pin_name.clone(),
            board_padstack.id,
            exact_rel,
            pin_info.rotation,
        ));
    }

    let mut outlines = Vec::with_capacity(current_package.outline.len());
    let mut outline_widths = Vec::with_capacity(current_package.outline.len());
    let mut outline_is_closed = Vec::with_capacity(current_package.outline.len());

    for current_shape in &current_package.outline {
        outlines.push(current_shape.transform_to_board_rel(transform));

        let path_coords = match current_shape {
            Shape::PolygonPath(path) => Some((path.width, &path.coordinate_arr)),
            Shape::PolylinePath(path) => Some((path.width, &path.coordinate_arr)),
            _ => None,
        };

        match path_coords {
            Some((width, coords)) => {
                let n = coords.len();
                outline_widths.push(width);
                outline_is_closed
                    .push(n >= 4 && coords[0] == coords[n - 2] && coords[1] == coords[n - 1]);
            }
            None => {
                outline_widths.push(0.0);
                outline_is_closed.push(true);
            }
        }
    }

    let keepouts = board_keepouts("keepout_", &current_package.keepouts, transform)?;
    let via_keepouts = board_keepouts("via_keepout_", &current_package.via_keepouts, transform)?;
    let place_keepouts =
        board_keepouts("place_keepout_", &current_package.place_keepouts, transform)?;

    Ok(Some(PackageParts {
        pins,
        outline: Some(outlines),
        outline_widths: Some(outline_widths),
        outline_is_closed: Some(outline_is_closed),
        keepouts,
        via_keepouts,
        place_keepouts,
        is_front: current_package.is_front,
    }))
}

fn board_keepouts(
    keepout_type: &str,
    keepout_list: &[ReadAreaScopeResult],
    transform: &CoordinateTransform,
) -> Result<Vec<Keepout>, DsnError> {
    let all_names_existing = keepout_list.iter().all(|k| k.area_name.is_some());
    let mut result = Vec::with_capacity(keepout_list.len());

    for (i, current_keepout) in keepout_list.iter().enumerate() {
        let name = if all_names_existing {
            current_keepout.area_name.clone().unwrap_or_default()
        } else {
            format!("{keepout_type}{}", i + 1)
        };
        let layer = current_keepout
            .shape_list
            .first()
            .and_then(|s| s.as_ref())
            .and_then(Shape::layer)
            .map_or(-1, |l| l.no);
        let area = Shape::transform_area_to_board_rel(&current_keepout.shape_list, transform)?;
        result.push(Keepout { name, area, layer });
    }

    Ok(result)
}

pub(crate) fn read_padstack_scope(
    lexer: &mut Lexer,
    layer_structure: &LayerStructure,
    transform: &CoordinateTransform,
    board_padstacks: &mut Padstacks,
    kicad_dsn_unit: Option<Unit>,
) -> Result<bool, DsnError> {
    let mut is_drillable = true;
    let mut placed_absolute = false;
    let mut drill_diameter = None;
    let mut shape_list = Vec::new();
    let mut next_token = lexer.next_token()?;
    let Token::Str(padstack_name) = &next_token else {
        return Ok(false);
    };
    let padstack_name = padstack_name.clone();
    lexer.set_scope_identifier(&padstack_name);

    while !next_token.is(Keyword::ClosedBracket) {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        if next_token == Token::Eof {
            return Ok(false);
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        if next_token.is(Keyword::Shape) {
            if let Some(mut current_shape) = Shape::read_scope(lexer, Some(layer_structure))? {
                if let Some(unit) = kicad_dsn_unit {
                    current_shape = kicad_round_rect_pad::correct(
                        &padstack_name,
                        current_shape,
                        unit,
                        transform,
                    );
                }
                shape_list.push(current_shape);
            }

            let mut current_next_token = lexer.next_token()?;

            while current_next_token.is(Keyword::OpenBracket) {
                skip_scope(lexer);
                current_next_token = lexer.next_token()?;
            }

            if !current_next_token.is(Keyword::ClosedBracket) {
                return Ok(false);
            }
        } else if next_token.is(Keyword::Attach) {
            is_drillable = read_on_off_scope(lexer)?;
        } else if next_token.is(Keyword::Absolute) {
            placed_absolute = read_on_off_scope(lexer)?;
        } else if matches!(&next_token, Token::Str(s) if s == "freerouting_drill_diameter") {
            let diameter = lexer.next_token()?.number().unwrap_or(f64::NAN);

            if !diameter.is_finite() || diameter < 0.0 || !lexer.next_closing_bracket()? {
                return Ok(false);
            }

            drill_diameter = Some(diameter);
        } else {
            skip_scope(lexer);
        }
    }

    if board_padstacks
        .get_by_name(&padstack_name)
        .is_some_and(|e| e.name == padstack_name)
    {
        return Ok(true);
    }

    if shape_list.is_empty() {
        return Ok(true);
    }

    let layer_count = layer_structure.layers.len();
    let mut is_generic_default = vec![false; layer_count];
    let mut layer_pieces: Vec<Vec<Piece>> = vec![Vec::new(); layer_count];

    for pad_shape in &shape_list {
        let validated_pieces = convex_pieces(pad_shape, transform);
        let Some(pad_layer) = pad_shape.layer() else {
            continue;
        };

        if pad_layer.is_pcb_layer() || pad_layer.is_signal_layer() {
            for l in 0..layer_count {
                if !is_generic_default[l] && layer_pieces[l].is_empty() {
                    is_generic_default[l] = true;
                }

                layer_pieces[l].extend(validated_pieces.iter().cloned());
            }
        } else {
            let Ok(shape_layer) = usize::try_from(layer_structure.get_no(&pad_layer.name)) else {
                return Ok(false);
            };

            if shape_layer >= layer_count {
                return Ok(false);
            }

            if is_generic_default[shape_layer] {
                layer_pieces[shape_layer].clear();
                is_generic_default[shape_layer] = false;
            }

            layer_pieces[shape_layer].extend(validated_pieces);
        }
    }

    let mut padstack_shapes = vec![None; layer_count];
    let mut auxiliary_shapes = vec![None; layer_count];
    let mut ovals = vec![None; layer_count];
    let mut has_ovals = false;
    let mut has_non_convex = false;

    for (l, pieces) in layer_pieces.into_iter().enumerate() {
        if pieces.is_empty() {
            continue;
        }

        if pieces.len() == 1 {
            let (shape, oval) = pieces.into_iter().next().expect("one piece");
            has_ovals |= oval.is_some();
            padstack_shapes[l] = Some(shape);
            ovals[l] = oval;
            continue;
        }

        has_non_convex = true;
        let core_index = pieces
            .iter()
            .position(|(s, _)| s.shape().contains(&Point::ZERO))
            .or_else(|| {
                let mut max_area = -1.0;
                let mut index = None;

                for (i, (s, _)) in pieces.iter().enumerate() {
                    let area = s.shape().area();

                    if area > max_area {
                        max_area = area;
                        index = Some(i);
                    }
                }

                index
            })
            .unwrap_or(0);
        let mut aux = Vec::with_capacity(pieces.len() - 1);

        for (i, (shape, _)) in pieces.into_iter().enumerate() {
            if i == core_index {
                padstack_shapes[l] = Some(shape);
            } else {
                aux.push(shape);
            }
        }

        auxiliary_shapes[l] = Some(aux);
    }

    let padstack = board_padstacks.add(
        padstack_name,
        padstack_shapes,
        Some(auxiliary_shapes),
        is_drillable,
        placed_absolute,
    );

    if let Some(diameter) = drill_diameter {
        padstack.set_explicit_drill_radius(Some(transform.dsn_to_board(diameter) / 2.0));
    }

    if has_non_convex {
        padstack.has_non_convex_geometry = true;
    }

    if has_ovals {
        padstack.set_ovals(Some(ovals));
    }

    Ok(true)
}

fn simplify(tile: TileShape) -> TileShape {
    match tile {
        TileShape::Simplex(s) => s.simplify(),
        other => other,
    }
}

fn convex_pieces(pad_shape: &Shape, transform: &CoordinateTransform) -> Vec<Piece> {
    let current_shape = pad_shape.transform_to_board_rel(transform);
    let mut pieces: Vec<Piece> = Vec::new();

    match current_shape {
        Some(BoardShape::Tile(t)) => {
            let oval = pad_oval(pad_shape, transform);
            pieces.push((ConvexShape::Tile(t), oval));
        }
        Some(BoardShape::Circle(c)) => {
            let oval = pad_oval(pad_shape, transform);
            pieces.push((ConvexShape::Circle(c), oval));
        }
        Some(BoardShape::Polygon(polygon)) => {
            let convex = polygon.split_to_convex().filter(|p| !p.is_empty());

            match convex {
                Some(convex) => {
                    for piece in convex {
                        pieces.push((ConvexShape::Tile(simplify(piece.clone())), None));
                    }
                }
                None => {
                    let hull = BoardShape::Polygon(polygon.convex_hull());
                    let fallback = hull.split_to_convex().and_then(|f| f.into_iter().next());

                    if let Some(fallback) = fallback {
                        pieces.push((ConvexShape::Tile(simplify(fallback)), None));
                    }
                }
            }
        }
        None => {}
    }

    let mut validated = Vec::with_capacity(pieces.len());

    for (piece, oval) in pieces {
        let (piece, oval) = if convex_dimension(&piece) < 2 {
            (convex_offset(&piece, 1.0), None)
        } else {
            (piece, oval)
        };

        if convex_dimension(&piece) >= 2 {
            validated.push((piece, oval));
        }
    }

    validated
}

fn pad_oval(pad_shape: &Shape, transform: &CoordinateTransform) -> Option<PadOval> {
    match pad_shape {
        Shape::PolygonPath(path) => path.pad_oval_rel(transform),
        _ => None,
    }
}

fn convex_dimension(shape: &ConvexShape) -> i32 {
    match shape {
        ConvexShape::Tile(t) => t.dimension(),
        ConvexShape::Circle(c) => c.dimension(),
    }
}

fn convex_offset(shape: &ConvexShape, distance: f64) -> ConvexShape {
    match shape {
        ConvexShape::Tile(t) => ConvexShape::Tile(t.offset(distance)),
        ConvexShape::Circle(c) => ConvexShape::Circle(c.offset(distance)),
    }
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter) {
    let board = p.board;
    let library = &board.library;

    p.file.start_scope();
    p.file.write("library");

    if let Some(packages) = &library.packages {
        for package_id in 1..=packages.count() as i32 {
            package::write_scope(p, packages.get(package_id));
        }
    }

    if let Some(padstacks) = &library.padstacks {
        for padstack_id in 1..=padstacks.count() as i32 {
            if let Some(padstack) = padstacks.get(padstack_id) {
                write_padstack_scope(p, padstack);
            }
        }
    }

    p.file.end_scope();
}

pub(crate) fn write_padstack_scope(p: &mut WriteScopeParameter, padstack: &Padstack) {
    let layer_count = p.board.layer_count();
    let first = (0..layer_count).find(|&l| padstack.shape(l).is_some());
    let last = (0..layer_count)
        .rev()
        .find(|&l| padstack.shape(l).is_some());
    let (Some(first), Some(last)) = (first, last) else {
        return;
    };

    p.file.start_scope();
    p.file.write("padstack ");
    p.write_identifier(&padstack.name);

    for layer_no in first..=last {
        let Some(shape) = padstack.shape(layer_no) else {
            continue;
        };
        let layer = p.dsn_layer(layer_no);
        let aux_shapes = padstack.auxiliary_shapes(layer_no).unwrap_or_default();

        for convex in std::iter::once(shape).chain(aux_shapes) {
            let dsn_shape = p
                .coordinate_transform
                .board_to_dsn_shape_rel(&convex.shape(), layer.clone());

            p.file.start_scope();
            p.file.write("shape");
            dsn_shape.write_scope(&mut p.file, &p.identifier);
            p.file.end_scope();
        }
    }

    if !padstack.attach_allowed {
        p.file.new_line();
        p.file.write("(attach off)");
    }

    if padstack.placed_absolute {
        p.file.new_line();
        p.file.write("(absolute on)");
    }

    if !p.compat_mode
        && let Some(drill_radius) = padstack.explicit_drill_radius()
    {
        let dsn_diameter = p.coordinate_transform.board_to_dsn(2.0 * drill_radius);
        let truncated = dsn_diameter as i64;
        let text = if dsn_diameter == truncated as f64 {
            truncated.to_string()
        } else {
            java_double::to_string(dsn_diameter)
        };

        p.file.new_line();
        p.file
            .write(&format!("(freerouting_drill_diameter {text})"));
    }

    p.file.end_scope();
}
