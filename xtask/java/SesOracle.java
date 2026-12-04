import app.freerouting.board.facade.BasicBoard;
import app.freerouting.io.BoardReadResult;
import app.freerouting.io.specctra.DsnReader;
import app.freerouting.io.specctra.SesWriter;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.stream.Stream;

public class SesOracle {

  public static void main(String[] args) throws Exception {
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
      String stem = relative.replaceAll("(?i)\\.dsn$", "");
      Files.createDirectories(outDir.resolve(stem).getParent());

      String error = null;
      byte[] ses = null;

      try {
        ses = write(board);
      } catch (Throwable e) {
        error = e.getClass().getSimpleName() + ": " + e.getMessage();
      }

      if (ses != null) {
        Files.write(outDir.resolve(stem + ".ses"), ses);
      } else {
        Files.writeString(outDir.resolve(stem + ".error"), error, StandardCharsets.UTF_8);
      }

      System.out.println(relative + (ses == null ? " ERROR" : ""));
    }
  }

  static byte[] write(Path dsn) throws Exception {
    String fileName = dsn.getFileName().toString();
    BoardReadResult result = DsnReader.readBoard(Files.readAllBytes(dsn), null, null, fileName);

    if (!(result instanceof BoardReadResult.Success success)) {
      throw new IllegalStateException(result.getClass().getSimpleName());
    }

    BasicBoard board = success.board();
    String name = fileName.contains(".") ? fileName.substring(0, fileName.lastIndexOf('.')) : fileName;
    ByteArrayOutputStream out = new ByteArrayOutputStream();
    SesWriter.write(board, out, name);

    return out.toByteArray();
  }
}
