import app.freerouting.geometry.planar.Circle;
import app.freerouting.geometry.planar.FloatPoint;
import app.freerouting.geometry.planar.IntBox;
import app.freerouting.geometry.planar.IntOctagon;
import app.freerouting.geometry.planar.IntPoint;
import app.freerouting.geometry.planar.Line;
import app.freerouting.geometry.planar.LineSegment;
import app.freerouting.geometry.planar.PlacementTransform;
import app.freerouting.geometry.planar.Point;
import app.freerouting.geometry.planar.PolygonShape;
import app.freerouting.geometry.planar.Polyline;
import app.freerouting.geometry.planar.RationalPoint;
import app.freerouting.geometry.planar.Shape;
import app.freerouting.geometry.planar.Side;
import app.freerouting.geometry.planar.Simplex;
import app.freerouting.geometry.planar.TileShape;
import java.io.IOException;
import java.io.PrintWriter;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Random;
import java.util.function.Supplier;

public class GeometryOracle {

  static int CASES = 400;
  static Random RANDOM = new Random(20261201L);
  static Field rationalX;
  static Field rationalY;
  static Field rationalZ;
  static PrintWriter out;

  public static void main(String[] args) throws Exception {
    rationalX = RationalPoint.class.getDeclaredField("x");
    rationalY = RationalPoint.class.getDeclaredField("y");
    rationalZ = RationalPoint.class.getDeclaredField("z");
    rationalX.setAccessible(true);
    rationalY.setAccessible(true);
    rationalZ.setAccessible(true);

    if (args.length > 2) {
      CASES = Integer.parseInt(args[1]);
      RANDOM = new Random(Long.parseLong(args[2]));
    }

    Path dir = Path.of(args[0]);
    Files.createDirectories(dir);

    write(dir, "line", GeometryOracle::lineCases);
    write(dir, "int_box", GeometryOracle::boxCases);
    write(dir, "int_octagon", GeometryOracle::octagonCases);
    write(dir, "simplex", GeometryOracle::simplexCases);
    write(dir, "polygon_shape", GeometryOracle::polygonCases);
    write(dir, "polyline", GeometryOracle::polylineCases);
    write(dir, "circle", GeometryOracle::circleCases);
    write(dir, "line_segment", GeometryOracle::segmentCases);
    write(dir, "placement", GeometryOracle::placementCases);
  }

  interface Cases {
    void run();
  }

  static void write(Path dir, String name, Cases cases) throws IOException {
    try (PrintWriter writer =
        new PrintWriter(Files.newBufferedWriter(dir.resolve(name + ".jsonl"), StandardCharsets.UTF_8))) {
      out = writer;
      cases.run();
    }
  }

  static void emit(String op, String input, Supplier<String> result) {
    String output;
    try {
      output = result.get();
    } catch (RuntimeException | StackOverflowError e) {
      return;
    }
    out.print("{\"op\":\"" + op + "\",\"in\":" + input + ",\"out\":" + output + "}\n");
  }

  static int coordinate() {
    int kind = RANDOM.nextInt(10);
    if (kind < 6) {
      return RANDOM.nextInt(201) - 100;
    }
    if (kind < 9) {
      return RANDOM.nextInt(20001) - 10000;
    }
    return RANDOM.nextInt(40_000_001) - 20_000_000;
  }

  static IntPoint point() {
    return new IntPoint(coordinate(), coordinate());
  }

  static final int[][] DIRECTIONS = {{1, 0}, {1, 1}, {0, 1}, {-1, 1}, {-1, 0}, {-1, -1}, {0, -1}, {1, -1}};

  static Line line() {
    IntPoint a = point();
    IntPoint b;
    if (RANDOM.nextInt(3) == 0) {
      int[] d = DIRECTIONS[RANDOM.nextInt(8)];
      int length = 1 + RANDOM.nextInt(50);
      b = new IntPoint(a.x + d[0] * length, a.y + d[1] * length);
    } else {
      do {
        b = point();
      } while (b.equals(a));
    }
    return new Line(a, b);
  }

  static double dbl() {
    return (RANDOM.nextDouble() - 0.5) * 200;
  }

  static IntOctagon octagon() {
    int cx = coordinate();
    int cy = coordinate();
    int lx = cx - RANDOM.nextInt(60);
    int rx = cx + RANDOM.nextInt(60);
    int ly = cy - RANDOM.nextInt(60);
    int uy = cy + RANDOM.nextInt(60);
    int ulx = lx - uy + RANDOM.nextInt(50);
    int lrx = rx - ly - RANDOM.nextInt(50);
    int llx = lx + ly + RANDOM.nextInt(50);
    int urx = rx + uy - RANDOM.nextInt(50);
    return new IntOctagon(lx, ly, rx, uy, ulx, lrx, llx, urx).normalize();
  }

  static IntOctagon nearOctagon(IntOctagon base) {
    int dx = RANDOM.nextInt(81) - 40;
    int dy = RANDOM.nextInt(81) - 40;
    IntOctagon shifted =
        new IntOctagon(
            base.leftX + dx - RANDOM.nextInt(20),
            base.bottomY + dy - RANDOM.nextInt(20),
            base.rightX + dx + RANDOM.nextInt(20),
            base.topY + dy + RANDOM.nextInt(20),
            base.upperLeftDiagonalX + dx - dy - RANDOM.nextInt(20),
            base.lowerRightDiagonalX + dx - dy + RANDOM.nextInt(20),
            base.lowerLeftDiagonalX + dx + dy - RANDOM.nextInt(20),
            base.upperRightDiagonalX + dx + dy + RANDOM.nextInt(20));
    return shifted.normalize();
  }

  static IntBox box() {
    int x = coordinate();
    int y = coordinate();
    return new IntBox(x, y, x + RANDOM.nextInt(100), y + RANDOM.nextInt(100));
  }

  static IntBox nearBox(IntBox base) {
    int x = base.ll.x + RANDOM.nextInt(121) - 60;
    int y = base.ll.y + RANDOM.nextInt(121) - 60;
    return new IntBox(x, y, x + RANDOM.nextInt(120), y + RANDOM.nextInt(120));
  }

  static IntPoint[] convexCorners(int cx, int cy) {
    int count = 3 + RANDOM.nextInt(6);
    double[] angles = new double[count];
    for (int i = 0; i < count; i++) {
      angles[i] = RANDOM.nextDouble() * 2 * Math.PI;
    }
    Arrays.sort(angles);
    double radius = 5 + RANDOM.nextInt(200);
    IntPoint[] corners = new IntPoint[count];
    for (int i = 0; i < count; i++) {
      corners[i] =
          new IntPoint(
              cx + (int) Math.round(radius * Math.cos(angles[i])),
              cy + (int) Math.round(radius * Math.sin(angles[i])));
    }
    return corners;
  }

  static Line[] edges(IntPoint[] corners) {
    Line[] lines = new Line[corners.length];
    for (int i = 0; i < corners.length; i++) {
      lines[i] = new Line(corners[i], corners[(i + 1) % corners.length]);
    }
    return lines;
  }

  static Line[] simplexLines() {
    return edges(convexCorners(coordinate(), coordinate()));
  }

  static Line[] nearSimplexLines(Line[] base) {
    Point a = base[0].a;
    IntPoint p = (IntPoint) a;
    return edges(convexCorners(p.x + RANDOM.nextInt(201) - 100, p.y + RANDOM.nextInt(201) - 100));
  }

  static IntPoint[] starCorners() {
    int cx = coordinate();
    int cy = coordinate();
    int count = 4 + RANDOM.nextInt(9);
    double[] angles = new double[count];
    for (int i = 0; i < count; i++) {
      angles[i] = RANDOM.nextDouble() * 2 * Math.PI;
    }
    Arrays.sort(angles);
    IntPoint[] corners = new IntPoint[count];
    for (int i = 0; i < count; i++) {
      double radius = 20 + RANDOM.nextInt(300);
      corners[i] =
          new IntPoint(
              cx + (int) Math.round(radius * Math.cos(angles[i])),
              cy + (int) Math.round(radius * Math.sin(angles[i])));
    }
    return corners;
  }

  static IntPoint[] pathCorners() {
    int count = 2 + RANDOM.nextInt(7);
    IntPoint[] corners = new IntPoint[count];
    IntPoint current = point();
    for (int i = 0; i < count; i++) {
      corners[i] = current;
      if (RANDOM.nextInt(2) == 0) {
        int[] d = DIRECTIONS[RANDOM.nextInt(8)];
        int length = 1 + RANDOM.nextInt(80);
        current = new IntPoint(current.x + d[0] * length, current.y + d[1] * length);
      } else {
        current = new IntPoint(current.x + RANDOM.nextInt(161) - 80, current.y + RANDOM.nextInt(161) - 80);
      }
    }
    return corners;
  }

  static String d(double value) {
    return "\"" + Long.toHexString(Double.doubleToRawLongBits(value)) + "\"";
  }

  static String p(Point point) {
    if (point == null) {
      return "null";
    }
    if (point instanceof IntPoint q) {
      return "[" + q.x + "," + q.y + "]";
    }
    try {
      return "[\""
          + rationalX.get(point)
          + "\",\""
          + rationalY.get(point)
          + "\",\""
          + rationalZ.get(point)
          + "\"]";
    } catch (IllegalAccessException e) {
      throw new IllegalStateException(e);
    }
  }

  static String fp(FloatPoint point) {
    return point == null ? "null" : "[" + d(point.x) + "," + d(point.y) + "]";
  }

  static String l(Line line) {
    return "[" + p(line.a) + "," + p(line.b) + "]";
  }

  static String lines(Line[] lines) {
    List<String> parts = new ArrayList<>();
    for (Line line : lines) {
      parts.add(l(line));
    }
    return "[" + String.join(",", parts) + "]";
  }

  static String points(Point[] points) {
    List<String> parts = new ArrayList<>();
    for (Point point : points) {
      parts.add(p(point));
    }
    return "[" + String.join(",", parts) + "]";
  }

  static String side(Side side) {
    return "\"" + side + "\"";
  }

  static String oct(IntOctagon o) {
    return "["
        + o.leftX
        + ","
        + o.bottomY
        + ","
        + o.rightX
        + ","
        + o.topY
        + ","
        + o.upperLeftDiagonalX
        + ","
        + o.lowerRightDiagonalX
        + ","
        + o.lowerLeftDiagonalX
        + ","
        + o.upperRightDiagonalX
        + "]";
  }

  static String bx(IntBox b) {
    return "[" + b.ll.x + "," + b.ll.y + "," + b.ur.x + "," + b.ur.y + "]";
  }

  static String tile(TileShape t) {
    if (t == null) {
      return "null";
    }
    if (t instanceof IntBox b) {
      return "{\"box\":" + bx(b) + "}";
    }
    if (t instanceof IntOctagon o) {
      return "{\"oct\":" + oct(o) + "}";
    }
    Line[] borders = new Line[t.borderLineCount()];
    for (int i = 0; i < borders.length; i++) {
      borders[i] = t.borderLine(i);
    }
    return "{\"simplex\":" + lines(borders) + "}";
  }

  static String cutout(TileShape[] tiles) {
    if (tiles == null) {
      throw new IllegalStateException("cutout failed");
    }
    return tiles(tiles);
  }

  static String tiles(TileShape[] tiles) {
    if (tiles == null) {
      return "null";
    }
    List<String> parts = new ArrayList<>();
    for (TileShape t : tiles) {
      parts.add(tile(t));
    }
    return "[" + String.join(",", parts) + "]";
  }

  static String shape(Shape shape) {
    if (shape instanceof TileShape t) {
      return tile(t);
    }
    if (shape instanceof Circle c) {
      return "{\"circle\":[" + c.center.x + "," + c.center.y + "," + c.radius + "]}";
    }
    return "{\"polygon\":" + points(((PolygonShape) shape).corners) + "}";
  }

  static String ints(int[] values) {
    List<String> parts = new ArrayList<>();
    for (int value : values) {
      parts.add(Integer.toString(value));
    }
    return "[" + String.join(",", parts) + "]";
  }

  static String corners(TileShape t) {
    Point[] result = new Point[t.borderLineCount()];
    for (int i = 0; i < result.length; i++) {
      result[i] = t.corner(i);
    }
    return points(result);
  }

  static void lineCases() {
    for (int i = 0; i < CASES; i++) {
      Line a = line();
      Line b = line();
      Line c = line();
      IntPoint q = point();
      String pair = "[" + l(a) + "," + l(b) + "]";
      emit("side_of", "[" + l(a) + "," + p(q) + "]", () -> side(a.sideOf(q)));
      emit("side_of_cut", "[" + l(a) + "," + l(b) + "," + l(c) + "]", () -> side(a.sideOf(b.intersection(c))));
      emit("intersection", pair, () -> a.isParallel(b) ? "null" : p(a.intersection(b)));
      emit("intersection_approx", pair, () -> fp(a.intersectionApprox(b)));
      emit("compare_to", pair, () -> Integer.toString(a.compareTo(b)));
      emit("direction_compare", pair, () -> Integer.toString(a.direction().compareTo(b.direction())));
      double distance = dbl();
      emit("translate", "[" + l(a) + "," + d(distance) + "]", () -> l(a.translate(distance)));
      emit("perpendicular_projection", "[" + l(a) + "," + p(q) + "]", () -> p(a.perpendicularProjection(q)));
      emit(
          "perpendicular_projection_cut",
          "[" + l(a) + "," + l(b) + "," + l(c) + "]",
          () -> p(a.perpendicularProjection(b.intersection(c))));
    }
  }

  static void boxCases() {
    for (int i = 0; i < CASES; i++) {
      IntBox a = box();
      IntBox b = nearBox(a);
      String pair = "[" + bx(a) + "," + bx(b) + "]";
      emit("intersection", pair, () -> tile(a.intersection(b)));
      emit("cutout", pair, () -> cutout(a.cutout(b)));
      IntPoint q = new IntPoint(a.ll.x + RANDOM.nextInt(161) - 30, a.ll.y + RANDOM.nextInt(161) - 30);
      emit("nearest_border_point", "[" + bx(a) + "," + p(q) + "]", () -> p(a.nearestBorderPoint(q)));
    }
  }

  static void octagonCases() {
    for (int i = 0; i < CASES; i++) {
      int[] raw = new int[8];
      for (int k = 0; k < 8; k++) {
        raw[k] = RANDOM.nextInt(201) - 100;
      }
      emit(
          "normalize",
          ints(raw),
          () -> oct(new IntOctagon(raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]).normalize()));

      IntOctagon a = octagon();
      IntOctagon b = nearOctagon(a);
      String pair = "[" + oct(a) + "," + oct(b) + "]";
      emit("intersection", pair, () -> tile(((TileShape) a).intersection(b)));
      emit("cutout", pair, () -> cutout(a.cutout(b)));
      emit("cutout_box", "[" + oct(a) + "," + bx(b.boundingBox()) + "]", () -> cutout(a.cutout(b.boundingBox())));
      emit("cutout_from_box", "[" + bx(b.boundingBox()) + "," + oct(a) + "]", () -> cutout(b.boundingBox().cutout(a)));
      double distance = dbl() / 4;
      emit("offset", "[" + oct(a) + "," + d(distance) + "]", () -> tile(a.offset(distance)));
      emit("corners", "[" + oct(a) + "]", () -> corners(a));
      emit("simplify", "[" + oct(a) + "]", () -> tile(a.simplify()));
      emit("to_simplex", "[" + oct(a) + "]", () -> tile(a.toSimplex()));
      IntPoint q = new IntPoint(a.leftX + RANDOM.nextInt(161) - 40, a.bottomY + RANDOM.nextInt(161) - 40);
      emit("contains", "[" + oct(a) + "," + p(q) + "]", () -> Boolean.toString(a.contains(q)));
      emit("nearest_border_point", "[" + oct(a) + "," + p(q) + "]", () -> p(a.nearestBorderPoint(q)));
    }
  }

  static void simplexCases() {
    for (int i = 0; i < CASES; i++) {
      Line[] a = simplexLines();
      Line[] b = nearSimplexLines(a);
      String pair = "[" + lines(a) + "," + lines(b) + "]";
      emit("get_instance", "[" + lines(a) + "]", () -> tile(Simplex.getInstance(a)));
      emit("simplify", "[" + lines(a) + "]", () -> tile(Simplex.getInstance(a).simplify()));
      emit("corners", "[" + lines(a) + "]", () -> corners(Simplex.getInstance(a)));
      emit(
          "intersection",
          pair,
          () -> tile(((TileShape) Simplex.getInstance(a)).intersection(Simplex.getInstance(b))));
      emit("cutout", pair, () -> cutout(Simplex.getInstance(a).cutout(Simplex.getInstance(b))));
      double distance = dbl() / 4;
      emit("offset", "[" + lines(a) + "," + d(distance) + "]", () -> tile(Simplex.getInstance(a).offset(distance)));
      Point first = a[0].a;
      IntPoint origin = (IntPoint) first;
      IntPoint q = new IntPoint(origin.x + RANDOM.nextInt(301) - 150, origin.y + RANDOM.nextInt(301) - 150);
      emit("contains", "[" + lines(a) + "," + p(q) + "]", () -> Boolean.toString(Simplex.getInstance(a).contains(q)));
      emit(
          "nearest_border_point",
          "[" + lines(a) + "," + p(q) + "]",
          () -> p(Simplex.getInstance(a).nearestBorderPoint(q)));
      IntOctagon o = octagon();
      emit(
          "intersection_octagon",
          "[" + lines(a) + "," + oct(o) + "]",
          () -> tile(((TileShape) Simplex.getInstance(a)).intersection(o)));
    }
  }

  static void polygonCases() {
    for (int i = 0; i < CASES; i++) {
      IntPoint[] corners = starCorners();
      emit("new", "[" + points(corners) + "]", () -> points(new PolygonShape(corners).corners));
      emit("split_to_convex", "[" + points(corners) + "]", () -> tiles(new PolygonShape(corners).splitToConvex()));
      emit("is_convex", "[" + points(corners) + "]", () -> Boolean.toString(new PolygonShape(corners).isConvex()));
    }
  }

  static void polylineCases() {
    for (int i = 0; i < CASES; i++) {
      IntPoint[] corners = pathCorners();
      emit("from_corners", "[" + points(corners) + "]", () -> lines(new Polyline(corners).lines));
      int halfWidth = 1 + RANDOM.nextInt(30);
      emit(
          "offset_shapes",
          "[" + points(corners) + "," + halfWidth + "]",
          () -> tiles(new Polyline(corners).offsetShapes(halfWidth)));
      Line[] raw = new Line[3 + RANDOM.nextInt(5)];
      for (int k = 0; k < raw.length; k++) {
        raw[k] = line();
      }
      emit("from_lines", "[" + lines(raw) + "]", () -> lines(new Polyline(raw).lines));
    }
  }

  static void circleCases() {
    for (int i = 0; i < CASES; i++) {
      IntPoint center = point();
      int radius = RANDOM.nextInt(500);
      int divisions = RANDOM.nextInt(20);
      String input = "[" + p(center) + "," + radius + "," + divisions + "]";
      emit("bounding_octagon", input, () -> tile(new Circle(center, radius).boundingOctagon()));
      emit("bounding_tile", input, () -> tile(new Circle(center, radius).boundingTileWithDivisions(divisions)));
    }
  }

  static void segmentCases() {
    for (int i = 0; i < CASES; i++) {
      IntPoint[] corners = pathCorners();
      IntOctagon o = new IntOctagon(
          corners[0].x - 40, corners[0].y - 40, corners[0].x + 40, corners[0].y + 40,
          corners[0].x - corners[0].y - 60, corners[0].x - corners[0].y + 60,
          corners[0].x + corners[0].y - 60, corners[0].x + corners[0].y + 60).normalize();
      emit(
          "border_intersections",
          "[" + points(corners) + "," + oct(o) + "]",
          () -> {
            Polyline polyline = new Polyline(corners);
            List<String> parts = new ArrayList<>();
            for (int k = 1; k < polyline.lines.length - 1; k++) {
              parts.add(ints(new LineSegment(polyline, k).borderIntersections(o)));
            }
            return "[" + String.join(",", parts) + "]";
          });
    }
  }

  static final double[] ROTATIONS = {0, 90, 180, 270, -90, 45, 30, 135.5, 360};

  static void placementCases() {
    for (int i = 0; i < CASES; i++) {
      FloatPoint location = new FloatPoint(coordinate(), coordinate());
      double rotation = ROTATIONS[RANDOM.nextInt(ROTATIONS.length)];
      boolean mirrored = RANDOM.nextBoolean();
      boolean rotateFirst = RANDOM.nextBoolean();
      FloatPoint offset = new FloatPoint(RANDOM.nextInt(101) - 50, RANDOM.nextInt(101) - 50);
      double pinRotation = ROTATIONS[RANDOM.nextInt(ROTATIONS.length)];
      IntOctagon o = octagon();
      String transform =
          "[" + fp(location) + "," + d(rotation) + "," + mirrored + "," + rotateFirst + "]";
      emit(
          "shape_octagon",
          "[" + transform + "," + oct(o) + "," + fp(offset) + "," + d(pinRotation) + "]",
          () ->
              shape(
                  new PlacementTransform(location, rotation, mirrored, rotateFirst)
                      .shape(o, offset, pinRotation)));
      IntPoint center = point();
      int radius = RANDOM.nextInt(100);
      emit(
          "shape_circle",
          "[" + transform + ",[" + p(center) + "," + radius + "]," + fp(offset) + "," + d(pinRotation) + "]",
          () ->
              shape(
                  new PlacementTransform(location, rotation, mirrored, rotateFirst)
                      .shape(new Circle(center, radius), offset, pinRotation)));
    }
  }
}
