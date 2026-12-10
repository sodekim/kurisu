package fixtures;

public final class Trace {
  private static final StringBuilder SB = new StringBuilder();

  private Trace() {}

  public static void reset() {
    SB.setLength(0);
  }

  public static void add(int v) {
    SB.append(v).append(',');
  }

  public static String text() {
    return SB.toString();
  }
}
