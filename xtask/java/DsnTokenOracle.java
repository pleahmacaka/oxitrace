import app.freerouting.io.specctra.parser.Keyword;
import app.freerouting.io.specctra.parser.SpecctraDsnStreamReader;
import java.io.InputStream;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.stream.Stream;

public class DsnTokenOracle {

  public static void main(String[] args) throws Exception {
    Path root = Path.of(args[0]);
    Path out = Path.of(args[1]);
    List<Path> files;
    try (Stream<Path> walk = Files.walk(root)) {
      files = walk.filter(p -> p.toString().toLowerCase().endsWith(".dsn")).sorted().toList();
    }
    for (Path file : files) {
      Path target = out.resolve(root.relativize(file).toString() + ".tokens");
      Files.createDirectories(target.getParent());
      try (InputStream in = Files.newInputStream(file);
          PrintWriter writer =
              new PrintWriter(Files.newBufferedWriter(target, StandardCharsets.UTF_8))) {
        dump(new SpecctraDsnStreamReader(in), writer);
      }
    }
  }

  static void dump(SpecctraDsnStreamReader scanner, PrintWriter writer) {
    try {
      for (Object token = scanner.nextToken(); token != null; token = scanner.nextToken()) {
        writer.println(encode(token));
      }
    } catch (Throwable e) {
      writer.println("E " + e.getClass().getSimpleName());
    }
  }

  static String encode(Object token) {
    if (token instanceof Keyword keyword) {
      return "K " + keyword.getName();
    }
    if (token instanceof Integer value) {
      return "I " + value;
    }
    if (token instanceof Double value) {
      return "D " + Long.toHexString(Double.doubleToRawLongBits(value));
    }
    String text = (String) token;
    return "S " + text.replace("\\", "\\\\").replace("\n", "\\n").replace("\r", "\\r");
  }
}
