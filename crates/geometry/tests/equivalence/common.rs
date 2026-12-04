use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use oxitrace_geometry::{
    FloatPoint, IntBox, IntOctagon, IntPoint, Line, Point, PolylineShapeOps, Shape, Side, TileShape,
};
use serde_json::{Value, json};

pub fn int(v: &Value) -> i32 {
    v.as_i64().expect("integer") as i32
}

pub fn dbl(v: &Value) -> f64 {
    f64::from_bits(u64::from_str_radix(v.as_str().expect("hex double"), 16).expect("hex digits"))
}

pub fn flag(v: &Value) -> bool {
    v.as_bool().expect("boolean")
}

pub fn int_point(v: &Value) -> IntPoint {
    IntPoint::new(int(&v[0]), int(&v[1]))
}

pub fn point(v: &Value) -> Point {
    Point::Int(int_point(v))
}

pub fn points(v: &Value) -> Vec<Point> {
    v.as_array().expect("points").iter().map(point).collect()
}

pub fn float_point(v: &Value) -> FloatPoint {
    FloatPoint::new(dbl(&v[0]), dbl(&v[1]))
}

pub fn line(v: &Value) -> Line {
    Line::new(int_point(&v[0]), int_point(&v[1]))
}

pub fn lines(v: &Value) -> Vec<Line> {
    v.as_array().expect("lines").iter().map(line).collect()
}

pub fn int_box(v: &Value) -> IntBox {
    IntBox::new(int(&v[0]), int(&v[1]), int(&v[2]), int(&v[3]))
}

pub fn octagon(v: &Value) -> IntOctagon {
    IntOctagon::new(
        int(&v[0]),
        int(&v[1]),
        int(&v[2]),
        int(&v[3]),
        int(&v[4]),
        int(&v[5]),
        int(&v[6]),
        int(&v[7]),
    )
}

pub fn enc_double(value: f64) -> Value {
    json!(format!("{:x}", value.to_bits()))
}

pub fn enc_point(p: &Point) -> Value {
    match p {
        Point::Int(q) => json!([q.x, q.y]),
        Point::Rational(r) => {
            let (x, y, z) = r.coordinates();

            json!([x.to_string(), y.to_string(), z.to_string()])
        }
    }
}

pub fn enc_opt_point(p: Option<Point>) -> Value {
    p.as_ref().map_or(Value::Null, enc_point)
}

pub fn enc_points(points: &[Point]) -> Value {
    Value::Array(points.iter().map(enc_point).collect())
}

pub fn enc_float_point(p: FloatPoint) -> Value {
    json!([enc_double(p.x), enc_double(p.y)])
}

pub fn enc_line(l: &Line) -> Value {
    json!([[l.a.x, l.a.y], [l.b.x, l.b.y]])
}

pub fn enc_lines(lines: &[Line]) -> Value {
    Value::Array(lines.iter().map(enc_line).collect())
}

pub fn enc_side(side: Side) -> Value {
    json!(match side {
        Side::OnTheLeft => "onTheLeft",
        Side::OnTheRight => "onTheRight",
        Side::Collinear => "collinear",
    })
}

pub fn enc_box(b: &IntBox) -> Value {
    json!([b.ll.x, b.ll.y, b.ur.x, b.ur.y])
}

pub fn enc_octagon(o: &IntOctagon) -> Value {
    json!([o.lx, o.ly, o.rx, o.uy, o.ulx, o.lrx, o.llx, o.urx])
}

pub fn enc_tile(t: &TileShape) -> Value {
    match t {
        TileShape::Box(b) => json!({ "box": enc_box(b) }),
        TileShape::Octagon(o) => json!({ "oct": enc_octagon(o) }),
        TileShape::Simplex(_) => {
            let borders: Vec<Line> = (0..t.border_line_count())
                .map(|i| t.border_line(i))
                .collect();

            json!({ "simplex": enc_lines(&borders) })
        }
    }
}

pub fn enc_tiles(tiles: &[TileShape]) -> Value {
    Value::Array(tiles.iter().map(enc_tile).collect())
}

pub fn enc_corners(t: &TileShape) -> Value {
    let corners: Vec<Point> = (0..t.border_line_count()).map(|i| t.corner(i)).collect();

    enc_points(&corners)
}

pub fn enc_shape(s: &Shape) -> Value {
    match s {
        Shape::Tile(t) => enc_tile(t),
        Shape::Circle(c) => json!({ "circle": [c.center.x, c.center.y, c.radius] }),
        Shape::Polygon(p) => json!({ "polygon": enc_points(&p.corners) }),
    }
}

fn oracle_path(name: &str) -> PathBuf {
    std::env::var_os("GEOMETRY_ORACLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../oracle/geometry"))
        .join(format!("{name}.jsonl"))
}

pub fn replay(name: &str, compute: impl Fn(&str, &Value) -> Value) {
    let path = oracle_path(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut totals: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut failures = Vec::new();

    std::panic::set_hook(Box::new(|_| {}));

    for (number, row) in text.lines().enumerate() {
        let case: Value = serde_json::from_str(row).expect("oracle row is JSON");
        let op = case["op"].as_str().expect("op").to_owned();
        let actual = catch_unwind(AssertUnwindSafe(|| compute(&op, &case["in"])));
        let entry = totals.entry(op.clone()).or_default();
        entry.0 += 1;

        let actual = match actual {
            Ok(value) => value,
            Err(payload) => {
                let message = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();

                json!({ "panic": message })
            }
        };

        if actual != case["out"] {
            entry.1 += 1;

            if failures.len() < 8 {
                failures.push(format!(
                    "line {}: {op}\n  in:       {}\n  expected: {}\n  actual:   {}",
                    number + 1,
                    case["in"],
                    case["out"],
                    actual
                ));
            }
        }
    }

    let _ = std::panic::take_hook();

    let failed: usize = totals.values().map(|t| t.1).sum();

    if failed > 0 {
        let summary: Vec<String> = totals
            .iter()
            .filter(|(_, t)| t.1 > 0)
            .map(|(op, t)| format!("{op}: {}/{} failed", t.1, t.0))
            .collect();

        panic!("{}\n{}", summary.join("\n"), failures.join("\n"));
    }
}
