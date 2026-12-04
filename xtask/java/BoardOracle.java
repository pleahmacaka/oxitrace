import app.freerouting.board.facade.BasicBoard;
import app.freerouting.board.model.items.ComponentOutline;
import app.freerouting.board.model.items.ConductionArea;
import app.freerouting.board.model.items.Item;
import app.freerouting.board.model.items.ObstacleArea;
import app.freerouting.board.model.items.Pin;
import app.freerouting.board.model.items.Via;
import app.freerouting.board.model.structure.BoardOutline;
import app.freerouting.board.model.structure.Component;
import app.freerouting.board.model.structure.Layer;
import app.freerouting.board.searchtree.ShapeSearchTree;
import app.freerouting.board.trace.PolylineTrace;
import app.freerouting.core.library.LogicalPart;
import app.freerouting.core.library.Package;
import app.freerouting.core.library.Padstack;
import app.freerouting.datastructures.ShapeTree;
import app.freerouting.datastructures.UndoableObjects;
import app.freerouting.geometry.planar.Area;
import app.freerouting.geometry.planar.Circle;
import app.freerouting.geometry.planar.IntBox;
import app.freerouting.geometry.planar.IntOctagon;
import app.freerouting.geometry.planar.IntPoint;
import app.freerouting.geometry.planar.Line;
import app.freerouting.geometry.planar.Point;
import app.freerouting.geometry.planar.PolygonShape;
import app.freerouting.geometry.planar.PolylineArea;
import app.freerouting.geometry.planar.PolylineShape;
import app.freerouting.geometry.planar.RationalPoint;
import app.freerouting.geometry.planar.Shape;
import app.freerouting.geometry.planar.TileShape;
import app.freerouting.geometry.planar.Vector;
import app.freerouting.io.BoardReadResult;
import app.freerouting.io.specctra.DsnReader;
import app.freerouting.rules.BoardRules;
import app.freerouting.rules.ClearanceMatrix;
import app.freerouting.rules.DefaultItemClearanceClasses;
import app.freerouting.rules.Net;
import app.freerouting.rules.NetClass;
import app.freerouting.rules.ViaInfo;
import app.freerouting.rules.ViaRule;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.lang.reflect.Field;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Iterator;
import java.util.LinkedList;
import java.util.List;
import java.util.function.Supplier;
import java.util.stream.Stream;

public class BoardOracle {

  static final int QUERY_ITEMS = 200;
  static Field rationalX;
  static Field rationalY;
  static Field rationalZ;

  public static void main(String[] args) throws Exception {
    rationalX = RationalPoint.class.getDeclaredField("x");
    rationalY = RationalPoint.class.getDeclaredField("y");
    rationalZ = RationalPoint.class.getDeclaredField("z");
    rationalX.setAccessible(true);
    rationalY.setAccessible(true);
    rationalZ.setAccessible(true);

    Path outDir = Path.of(args[0]);
    Path cwd = Path.of("").toAbsolutePath();
    List<Path> boards = new ArrayList<>();

    for (int i = 1; i < args.length; i++) {
      try (Stream<Path> walk = Files.walk(Path.of(args[i]))) {
        walk.filter(f -> f.toString().toLowerCase().endsWith(".dsn")).sorted().forEach(boards::add);
      }
    }

    for (Path board : boards) {
      String relative = cwd.relativize(board.toAbsolutePath()).toString().replace('\\', '/');
      Path out = outDir.resolve(relative.replaceAll("(?i)\\.dsn$", "") + ".json");
      Files.createDirectories(out.getParent());

      String json;
      try {
        json = dump(board);
      } catch (Throwable e) {
        StringWriter trace = new StringWriter();
        e.printStackTrace(new PrintWriter(trace));
        json = "{\"error\":" + str(trace.toString()) + "}";
      }

      Files.writeString(out, json, StandardCharsets.UTF_8);
      System.out.println(relative + (json.startsWith("{\"error\"") ? " ERROR" : ""));
    }
  }

  static String dump(Path dsn) throws Exception {
    byte[] bytes = Files.readAllBytes(dsn);
    BoardReadResult result = DsnReader.readBoard(bytes, null, null, dsn.getFileName().toString());

    BasicBoard board;
    if (result instanceof BoardReadResult.Success s) {
      board = s.board();
    } else if (result instanceof BoardReadResult.OutlineMissing m) {
      board = m.board();
    } else {
      return "{\"result\":" + str(result.getClass().getSimpleName()) + ",\"detail\":" + str(result.toString()) + "}";
    }

    Obj o = new Obj();
    o.put("result", str(result.getClass().getSimpleName()));
    o.put("board", str(board.getClass().getSimpleName()));
    o.put("bounding_box", bx(board.boundingBox));
    o.put("unit", str(String.valueOf(board.communication.unit)));
    o.put("resolution", Integer.toString(board.communication.resolution));
    o.put("layers", layers(board));
    o.put("rules", rules(board.rules, board.getLayerCount()));
    o.put("padstacks", padstacks(board));
    o.put("packages", packages(board));
    o.put("logical_parts", logicalParts(board));
    o.put("components", components(board));

    List<Item> items = new ArrayList<>();
    Iterator<UndoableObjects.UndoableObjectNode> it = board.itemList.startReadObject();
    for (Item item = (Item) board.itemList.readObject(it);
        item != null;
        item = (Item) board.itemList.readObject(it)) {
      items.add(item);
    }

    ShapeSearchTree tree = board.searchTreeManager.getDefaultTree();
    o.put("items", list(items, x -> item(x, tree)));
    o.put("tree", tree(tree));

    return o.toString();
  }

  static String layers(BasicBoard board) {
    List<String> parts = new ArrayList<>();
    for (Layer layer : board.layerStructure.layers) {
      parts.add("[" + str(layer.name) + "," + layer.isSignal + "," + (layer.zMm == null ? "null" : d(layer.zMm)) + "]");
    }
    return arr(parts);
  }

  static String rules(BoardRules rules, int layerCount) {
    Obj o = new Obj();
    ClearanceMatrix matrix = rules.clearanceMatrix;
    int classes = matrix.getClassCount();

    List<String> names = new ArrayList<>();
    for (int i = 0; i < classes; i++) {
      names.add(str(matrix.getName(i)));
    }

    List<String> perLayer = new ArrayList<>();
    for (int layer = 0; layer < layerCount; layer++) {
      List<String> rows = new ArrayList<>();
      for (int i = 0; i < classes; i++) {
        int[] row = new int[classes];
        for (int j = 0; j < classes; j++) {
          row[j] = matrix.getValue(i, j, layer, false);
        }
        rows.add(ints(row));
      }
      perLayer.add(arr(rows));
    }

    o.put("clearance_classes", arr(names));
    o.put("clearance_matrix", arr(perLayer));

    List<String> netClasses = new ArrayList<>();
    for (int i = 0; i < rules.netClasses.count(); i++) {
      NetClass c = rules.netClasses.get(i);
      int[] halfWidths = new int[c.layerCount()];
      boolean[] active = new boolean[c.layerCount()];
      for (int layer = 0; layer < halfWidths.length; layer++) {
        halfWidths[layer] = c.getTraceHalfWidth(layer);
        active[layer] = c.isActiveRoutingLayer(layer);
      }

      List<String> defaults = new ArrayList<>();
      for (DefaultItemClearanceClasses.ItemClass k : DefaultItemClearanceClasses.ItemClass.values()) {
        defaults.add(Integer.toString(c.defaultItemClearanceClasses.get(k)));
      }

      Obj n = new Obj();
      n.put("name", str(c.getName()));
      n.put("trace_half_widths", ints(halfWidths));
      n.put("active_layers", bools(active));
      n.put("trace_clearance_class", Integer.toString(c.getTraceClearanceClass()));
      n.put("via_rule", c.getViaRule() == null ? "null" : str(c.getViaRule().name));
      n.put("default_item_clearance_classes", arr(defaults));
      n.put("shove_fixed", Boolean.toString(c.isShoveFixed()));
      n.put("pull_tight", Boolean.toString(c.getPullTight()));
      n.put("ignore_cycles_with_areas", Boolean.toString(c.getIgnoreCyclesWithAreas()));
      n.put("min_trace_length", d(c.getMinimumTraceLength()));
      n.put("max_trace_length", d(c.getMaximumTraceLength()));
      n.put("ignored_by_autorouter", Boolean.toString(c.isIgnoredByAutorouter));
      n.put("routed_first", Boolean.toString(c.isRoutedFirst));
      netClasses.add(n.toString());
    }
    o.put("net_classes", arr(netClasses));

    List<String> nets = new ArrayList<>();
    for (int i = 1; i <= rules.nets.maxNetNumber(); i++) {
      Net net = rules.nets.get(i);
      if (net == null) {
        nets.add("null");
        continue;
      }
      nets.add("["
          + str(net.name) + ","
          + net.subnetNumber + ","
          + net.netNumber + ","
          + (net.getNetClass() == null ? "null" : str(net.getNetClass().getName())) + ","
          + net.containsPlane() + "]");
    }
    o.put("nets", arr(nets));

    List<String> viaInfos = new ArrayList<>();
    for (int i = 0; i < rules.viaInfos.count(); i++) {
      ViaInfo v = rules.viaInfos.get(i);
      viaInfos.add("["
          + str(v.getName()) + ","
          + (v.getPadstack() == null ? "null" : str(v.getPadstack().name)) + ","
          + v.getClearanceClassIndex() + ","
          + v.attachSmdAllowed() + "]");
    }
    o.put("via_infos", arr(viaInfos));

    List<String> viaRules = new ArrayList<>();
    for (ViaRule r : rules.viaRules) {
      List<String> vias = new ArrayList<>();
      for (int i = 0; i < r.viaCount(); i++) {
        vias.add(str(r.getVia(i).getName()));
      }
      viaRules.add("[" + str(r.name) + "," + arr(vias) + "]");
    }
    o.put("via_rules", arr(viaRules));

    o.put("min_trace_half_width", safe(() -> Integer.toString(rules.getMinTraceHalfWidth())));
    o.put("max_trace_half_width", safe(() -> Integer.toString(rules.getMaxTraceHalfWidth())));
    o.put("min_net_class_trace_half_width", safe(() -> Integer.toString(rules.getMinNetClassTraceHalfWidth())));
    o.put("min_allowed_trace_half_width", safe(() -> Integer.toString(rules.getMinAllowedTraceHalfWidth())));
    o.put("hole_clearance", safe(() -> Integer.toString(rules.getHoleClearance())));
    o.put("min_hole_to_hole", safe(() -> Integer.toString(rules.getMinHoleToHole())));
    o.put("exact_copper", safe(() -> Boolean.toString(rules.isExactCopper())));
    o.put("via_in_pad", safe(() -> Boolean.toString(rules.isViaInPad())));
    o.put("via_touching_pad", safe(() -> Boolean.toString(rules.isViaTouchingPad())));
    o.put("pin_edge_to_turn_dist", safe(() -> d(rules.getPinEdgeToTurnDist())));
    o.put("ignore_conduction", safe(() -> Boolean.toString(rules.getIgnoreConduction())));
    o.put("trace_angle_restriction", safe(() -> str(String.valueOf(rules.getTraceAngleRestriction()))));
    o.put("slow_autoroute_algorithm", safe(() -> Boolean.toString(rules.getUseSlowAutorouteAlgorithm())));
    o.put("default_via_diameter", safe(() -> d(rules.getDefaultViaDiameter())));

    return o.toString();
  }

  static String padstacks(BasicBoard board) {
    if (board.library.padstacks == null) {
      return "null";
    }
    List<String> parts = new ArrayList<>();
    for (int id = 1; id <= board.library.padstacks.count(); id++) {
      Padstack p = board.library.padstacks.get(id);
      List<String> shapes = new ArrayList<>();
      for (int layer = 0; layer < p.boardLayerCount(); layer++) {
        shapes.add(shape(p.getShape(layer)));
      }

      Obj o = new Obj();
      o.put("id", Integer.toString(p.id));
      o.put("name", str(p.name));
      o.put("shapes", arr(shapes));
      o.put("from_layer", Integer.toString(p.fromLayer()));
      o.put("to_layer", Integer.toString(p.toLayer()));
      o.put("attach_allowed", Boolean.toString(p.attachAllowed));
      o.put("placed_absolute", Boolean.toString(p.placedAbsolute));
      o.put("hole_only", Boolean.toString(p.holeOnly));
      o.put("drill_radius", d(p.getDrillRadius()));
      parts.add(o.toString());
    }
    return arr(parts);
  }

  static String packages(BasicBoard board) {
    if (board.library.packages == null) {
      return "null";
    }
    List<String> parts = new ArrayList<>();
    for (int id = 1; id <= board.library.packages.count(); id++) {
      Package p = board.library.packages.get(id);
      List<String> pins = new ArrayList<>();
      for (int i = 0; i < p.pinCount(); i++) {
        Package.Pin pin = p.getPin(i);
        pins.add("[" + str(pin.name) + "," + pin.padstackId + "," + vec(pin.relativeLocation) + "," + d(pin.rotationInDegree) + "]");
      }

      List<String> outline = new ArrayList<>();
      for (Shape s : p.outline) {
        outline.add(shape(s));
      }

      Obj o = new Obj();
      o.put("id", Integer.toString(p.id));
      o.put("name", str(p.name));
      o.put("is_front", Boolean.toString(p.isFront));
      o.put("pins", arr(pins));
      o.put("outline", arr(outline));
      o.put("keepouts", keepouts(p.keepouts));
      o.put("via_keepouts", keepouts(p.viaKeepouts));
      o.put("place_keepouts", keepouts(p.placeKeepoutArr));
      parts.add(o.toString());
    }
    return arr(parts);
  }

  static String keepouts(Package.Keepout[] keepouts) {
    List<String> parts = new ArrayList<>();
    for (Package.Keepout k : keepouts) {
      parts.add("[" + str(k.name) + "," + k.layer + "," + area(k.area) + "]");
    }
    return arr(parts);
  }

  static String logicalParts(BasicBoard board) {
    if (board.library.logicalParts == null) {
      return "null";
    }
    List<String> parts = new ArrayList<>();
    for (int id = 1; id <= board.library.logicalParts.count(); id++) {
      LogicalPart p = board.library.logicalParts.get(id);
      List<String> pins = new ArrayList<>();
      for (int i = 0; i < p.pinCount(); i++) {
        LogicalPart.PartPin pin = p.getPin(i);
        pins.add("[" + pin.pinIndex + "," + str(pin.pinName) + "," + str(pin.gateName) + ","
            + pin.gateSwapCode + "," + str(pin.gatePinName) + "," + pin.gatePinSwapCode + "]");
      }
      parts.add("[" + str(p.name) + "," + arr(pins) + "]");
    }
    return arr(parts);
  }

  static String components(BasicBoard board) {
    List<String> parts = new ArrayList<>();
    for (Component c : board.components.getAll()) {
      parts.add("["
          + c.id + ","
          + str(c.name) + ","
          + p(c.getLocation()) + ","
          + d(c.getRotationInDegree()) + ","
          + c.placedOnFront() + ","
          + (c.getPackage() == null ? "null" : str(c.getPackage().name)) + ","
          + c.positionFixed + "]");
    }
    return arr(parts);
  }

  static String item(Item item, ShapeSearchTree tree) {
    Obj o = new Obj();
    o.put("id", Integer.toString(item.getId()));
    o.put("type", str(item.getClass().getSimpleName()));

    int[] nets = new int[item.netCount()];
    for (int i = 0; i < nets.length; i++) {
      nets[i] = item.getNetNumber(i);
    }
    o.put("nets", ints(nets));
    o.put("clearance_class", Integer.toString(item.clearanceClassIndex()));
    o.put("fixed", str(String.valueOf(item.getFixedState())));
    o.put("component", Integer.toString(item.getComponentId()));
    o.put("first_layer", Integer.toString(item.firstLayer()));
    o.put("last_layer", Integer.toString(item.lastLayer()));

    if (item instanceof Pin pin) {
      o.put("pin_index", Integer.toString(pin.getPinIndex()));
      o.put("center", p(pin.getCenter()));
      o.put("padstack", str(pin.getPadstack().name));
    } else if (item instanceof Via via) {
      o.put("center", p(via.getCenter()));
      o.put("padstack", str(via.getPadstack().name));
      o.put("attach_allowed", Boolean.toString(via.attachAllowed));
    } else if (item instanceof PolylineTrace trace) {
      o.put("half_width", Integer.toString(trace.getHalfWidth()));
      o.put("layer", Integer.toString(trace.getLayer()));
      o.put("corners", points(trace.polyline().corners()));
    } else if (item instanceof ObstacleArea area) {
      o.put("layer", Integer.toString(area.getLayer()));
      o.put("name", area.name == null ? "null" : str(area.name));
      o.put("relative_area", area(area.getRelativeArea()));
      o.put("translation", vec(area.getTranslation()));
      o.put("rotation", d(area.getRotationInDegree()));
      o.put("side_changed", Boolean.toString(area.getSideChanged()));
      o.put("area", area(area.getArea()));
      if (area instanceof ConductionArea conduction) {
        o.put("is_obstacle", Boolean.toString(conduction.getIsObstacle()));
      }
    } else if (item instanceof BoardOutline outline) {
      List<String> shapes = new ArrayList<>();
      for (int i = 0; i < outline.shapeCount(); i++) {
        shapes.add(shape(outline.getShape(i)));
      }
      o.put("shapes", arr(shapes));
      o.put("half_width", Integer.toString(outline.getHalfWidth()));
    } else if (item instanceof ComponentOutline outline) {
      o.put("layer", Integer.toString(outline.getLayer()));
      o.put("is_front", Boolean.toString(outline.isFront()));
      o.put("area", area(outline.getArea()));
    }

    List<String> treeShapes = new ArrayList<>();
    for (int i = 0; i < item.treeShapeCount(tree); i++) {
      treeShapes.add("[" + item.shapeLayer(i) + "," + tile(item.getTreeShape(tree, i)) + "]");
    }
    o.put("tree_shapes", arr(treeShapes));

    return o.toString();
  }

  static String tree(ShapeSearchTree tree) {
    Obj o = new Obj();
    o.put("compensated_clearance_class", Integer.toString(tree.compensatedClearanceClassNo));
    o.put("clearance_compensation_used", Boolean.toString(tree.isClearanceCompensationUsed()));

    ShapeTree.Leaf[] leaves = tree.toArray();
    List<String> leafParts = new ArrayList<>();
    for (ShapeTree.Leaf leaf : leaves) {
      leafParts.add("[" + ((Item) leaf.object).getId() + "," + leaf.shapeIndexInObject + "," + leaf.distanceToRoot() + "]");
    }
    o.put("leaves", arr(leafParts));

    List<Item> queried = new ArrayList<>();
    for (ShapeTree.Leaf leaf : leaves) {
      Item item = (Item) leaf.object;
      if (leaf.shapeIndexInObject == 0 && queried.size() < QUERY_ITEMS) {
        queried.add(item);
      }
    }
    queried.sort(null);

    List<String> queries = new ArrayList<>();
    for (Item item : queried) {
      TileShape shape = item.getTreeShape(tree, 0);
      int layer = item.shapeLayer(0);
      Collection<ShapeTree.TreeEntry> entries = new LinkedList<>();
      tree.overlappingTreeEntries(shape, layer, entries);

      List<String> found = new ArrayList<>();
      for (ShapeTree.TreeEntry e : entries) {
        found.add("[" + ((Item) e.object).getId() + "," + e.shapeIndexInObject + "]");
      }
      queries.add("[" + item.getId() + "," + layer + "," + arr(found) + "]");
    }
    o.put("queries", arr(queries));

    return o.toString();
  }

  static String safe(Supplier<String> value) {
    try {
      return value.get();
    } catch (RuntimeException e) {
      return "null";
    }
  }

  interface Encoder<T> {
    String encode(T value);
  }

  static <T> String list(List<T> values, Encoder<T> encoder) {
    List<String> parts = new ArrayList<>();
    for (T value : values) {
      parts.add(encoder.encode(value));
    }
    return arr(parts);
  }

  static final class Obj {

    final StringBuilder sb = new StringBuilder("{");

    void put(String key, String json) {
      if (sb.length() > 1) {
        sb.append(',');
      }
      sb.append('"').append(key).append("\":").append(json);
    }

    @Override
    public String toString() {
      return sb + "}";
    }
  }

  static String arr(List<String> parts) {
    return "[" + String.join(",", parts) + "]";
  }

  static String str(String s) {
    StringBuilder sb = new StringBuilder("\"");
    for (char c : s.toCharArray()) {
      switch (c) {
        case '"' -> sb.append("\\\"");
        case '\\' -> sb.append("\\\\");
        case '\n' -> sb.append("\\n");
        case '\r' -> sb.append("\\r");
        case '\t' -> sb.append("\\t");
        default -> {
          if (c < 0x20) {
            sb.append(String.format("\\u%04x", (int) c));
          } else {
            sb.append(c);
          }
        }
      }
    }
    return sb.append('"').toString();
  }

  static String d(double value) {
    return "\"" + Long.toHexString(Double.doubleToRawLongBits(value)) + "\"";
  }

  static String ints(int[] values) {
    List<String> parts = new ArrayList<>();
    for (int value : values) {
      parts.add(Integer.toString(value));
    }
    return arr(parts);
  }

  static String bools(boolean[] values) {
    List<String> parts = new ArrayList<>();
    for (boolean value : values) {
      parts.add(Boolean.toString(value));
    }
    return arr(parts);
  }

  static String p(Point point) {
    if (point == null) {
      return "null";
    }
    if (point instanceof IntPoint q) {
      return "[" + q.x + "," + q.y + "]";
    }
    try {
      return "[\"" + rationalX.get(point) + "\",\"" + rationalY.get(point) + "\",\"" + rationalZ.get(point) + "\"]";
    } catch (IllegalAccessException e) {
      throw new IllegalStateException(e);
    }
  }

  static String vec(Vector v) {
    if (v == null) {
      return "null";
    }
    return p(Point.ZERO.translateBy(v));
  }

  static String points(Point[] points) {
    List<String> parts = new ArrayList<>();
    for (Point point : points) {
      parts.add(p(point));
    }
    return arr(parts);
  }

  static String l(Line line) {
    return "[" + p(line.a) + "," + p(line.b) + "]";
  }

  static String oct(IntOctagon o) {
    return "[" + o.leftX + "," + o.bottomY + "," + o.rightX + "," + o.topY + ","
        + o.upperLeftDiagonalX + "," + o.lowerRightDiagonalX + ","
        + o.lowerLeftDiagonalX + "," + o.upperRightDiagonalX + "]";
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
    List<String> borders = new ArrayList<>();
    for (int i = 0; i < t.borderLineCount(); i++) {
      borders.add(l(t.borderLine(i)));
    }
    return "{\"simplex\":" + arr(borders) + "}";
  }

  static String shape(Shape shape) {
    if (shape == null) {
      return "null";
    }
    if (shape instanceof TileShape t) {
      return tile(t);
    }
    if (shape instanceof Circle c) {
      return "{\"circle\":[" + c.center.x + "," + c.center.y + "," + c.radius + "]}";
    }
    if (shape instanceof PolygonShape polygon) {
      return "{\"polygon\":" + points(polygon.corners) + "}";
    }
    throw new IllegalStateException("unknown shape " + shape.getClass());
  }

  static String area(Area area) {
    if (area == null) {
      return "null";
    }
    if (area instanceof PolylineArea a) {
      List<String> holes = new ArrayList<>();
      for (PolylineShape hole : a.getHoles()) {
        holes.add(shape(hole));
      }
      return "{\"area\":{\"border\":" + shape(a.getBorder()) + ",\"holes\":" + arr(holes) + "}}";
    }
    return shape((Shape) area);
  }
}
