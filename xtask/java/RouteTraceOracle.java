import app.freerouting.autoroute.AutorouteAttemptState;
import app.freerouting.autoroute.FailureReason;
import app.freerouting.autoroute.RoutingFailureLog;
import app.freerouting.board.model.items.Item;
import app.freerouting.board.model.items.Via;
import app.freerouting.board.state.BoardObserverAdaptor;
import app.freerouting.board.trace.PolylineTrace;
import app.freerouting.core.RoutingJob;
import app.freerouting.core.facade.CancellationToken;
import app.freerouting.core.facade.HeadlessRoutingSession;
import app.freerouting.geometry.planar.FloatPoint;
import app.freerouting.geometry.planar.IntPoint;
import app.freerouting.geometry.planar.Point;
import app.freerouting.settings.SettingsMerger;
import app.freerouting.settings.sources.CliSettings;
import app.freerouting.settings.sources.DefaultSettings;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.UUID;

public class RouteTraceOracle {

  static final List<String> LINES = new ArrayList<>();

  public static void main(String[] args) throws Exception {
    File dsn = new File(args[0]);
    Path out = Path.of(args[1]);
    String mode = args.length > 2 ? args[2] : "autoroute";
    boolean optimizer = mode.equals("optimizer") || mode.equals("full");
    boolean fanout = mode.equals("fanout") || mode.equals("full");
    String[] cli = {
      "--gui.enabled=false",
      "--api_server.enabled=false",
      "--usage_and_diagnostic_data.disable_analytics=true",
      "--router.max_threads=1",
      "--router.optimizer.enabled=" + optimizer,
      "--router.fanout.enabled=" + fanout,
      "--router.job_timeout=00:30:00"
    };

    RoutingJob job = new RoutingJob(UUID.randomUUID());
    job.setInput(dsn);
    String baseName = dsn.getName().replaceFirst("[.][^.]*$", "");
    File rules = new File(dsn.getAbsoluteFile().getParentFile(), baseName + ".rules");
    HeadlessRoutingSession session =
        HeadlessRoutingSession.builder()
            .routingJob(job)
            .baseSettingsMerger(new SettingsMerger(new DefaultSettings(), new CliSettings(cli)))
            .designBytes(Files.readAllBytes(dsn.toPath()))
            .designName(dsn.getName())
            .rulesBytes(rules.exists() ? Files.readAllBytes(rules.toPath()) : null)
            .rulesName(rules.exists() ? rules.getName() : null)
            .prepare();

    session.board().communication.observers = new Recorder();
    session.board().failureLog = new AttemptLog();
    session.route(CancellationToken.none(), null, false, false);

    Files.createDirectories(out.toAbsolutePath().getParent());
    Files.write(out, LINES, StandardCharsets.UTF_8);
  }

  static class Recorder extends BoardObserverAdaptor {

    final Set<Integer> removed = new HashSet<>();

    @Override
    public void notifyNew(Item item) {
      removed.remove(item.getId());
      LINES.add(item("new", item));
    }

    @Override
    public void notifyChanged(Item item) {
      LINES.add(item("chg", item));
    }

    @Override
    public void notifyDeleted(Item item) {
      if (!removed.add(item.getId())) {
        return;
      }

      LINES.add("{\"e\":\"del\",\"id\":" + item.getId() + "}");
    }
  }

  static class AttemptLog extends RoutingFailureLog {

    @Override
    public void recordSuccess(Item item, String netName) {
      super.recordSuccess(item, netName);
      attempt(item, netName, "OK");
    }

    @Override
    public void recordFailure(
        Item item,
        int passNo,
        AutorouteAttemptState state,
        String reason,
        FailureReason failureReason,
        String netName) {
      super.recordFailure(item, passNo, state, reason, failureReason, netName);
      attempt(item, netName, state.name());
    }
  }

  static void attempt(Item item, String netName, String state) {
    LINES.add(
        "{\"e\":\"attempt\",\"item\":"
            + item.getId()
            + ",\"net\":\""
            + netName
            + "\""
            + ",\"state\":\""
            + state
            + "\",\"maxid\":"
            + item.board.communication.idGenerator.maxGeneratedId()
            + "}");
  }

  static String item(String kind, Item item) {
    StringBuilder line = new StringBuilder();
    line.append("{\"e\":\"").append(kind).append("\",\"id\":").append(item.getId());
    line.append(",\"type\":\"").append(item.getClass().getSimpleName()).append("\",\"nets\":[");

    for (int i = 0; i < item.netCount(); i++) {
      line.append(i > 0 ? "," : "").append(item.getNetNumber(i));
    }

    line.append(']');

    if (item instanceof PolylineTrace trace) {
      line.append(",\"layer\":").append(trace.getLayer());
      line.append(",\"hw\":").append(trace.getHalfWidth()).append(",\"corners\":[");

      for (int i = 0; i < trace.polyline().cornerCount(); i++) {
        line.append(i > 0 ? "," : "").append(point(trace.polyline().corner(i)));
      }

      line.append(']');
    } else if (item instanceof Via via) {
      line.append(",\"center\":").append(point(via.getCenter()));
      line.append(",\"padstack\":").append(via.getPadstack().id);
    }

    return line.append('}').toString();
  }

  static String point(Point point) {
    if (point instanceof IntPoint p) {
      return "[" + p.x + "," + p.y + "]";
    }

    FloatPoint f = point.toFloat();

    return String.format(Locale.ROOT, "\"%.3f,%.3f\"", f.x, f.y);
  }
}
