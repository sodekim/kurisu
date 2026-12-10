package fixtures;

/** Runs the same inputs against the original and the decompiled class. */
public final class Harness {
  private Harness() {}

  public static void main(String[] args) {
    for (int p : new int[] {-2, -1, 0, 1, 2, 3, 4}) {
      Trace.reset();
      Fixtures.diamond(p);
      System.out.println("diamond " + p + " | " + Trace.text());
    }
    for (int p : new int[] {-2, -1, 0, 1, 2, 3, 4}) {
      Trace.reset();
      Fixtures.noElse(p);
      System.out.println("noElse " + p + " | " + Trace.text());
    }
    for (int p : new int[] {-1, 0, 1, 2, 3}) {
      for (int q : new int[] {-2, 0, 2}) {
        Trace.reset();
        Fixtures.nestedIf(p, q);
        System.out.println("nestedIf " + p + " " + q + " | " + Trace.text());
      }
    }
    for (int n : new int[] {-1, 0, 1, 2, 3, 4, 6}) {
      Trace.reset();
      Fixtures.whileLoop(n);
      System.out.println("whileLoop " + n + " | " + Trace.text());
    }
    for (int n : new int[] {-1, 0, 1, 2, 3, 4}) {
      Trace.reset();
      Fixtures.doWhile(n);
      System.out.println("doWhile " + n + " | " + Trace.text());
    }
    for (int n : new int[] {-1, 0, 1, 3, 6, 8}) {
      Trace.reset();
      Fixtures.forLoop(n);
      System.out.println("forLoop " + n + " | " + Trace.text());
    }
    for (int k : new int[] {-2, -1, 0, 1, 2, 3, 5}) {
      Trace.reset();
      Fixtures.switchFall(k);
      System.out.println("switchFall " + k + " | " + Trace.text());
    }
    for (int n : new int[] {0, 1, 2, 3, 4}) {
      Trace.reset();
      Fixtures.nestedLabeled(n);
      System.out.println("nestedLabeled " + n + " | " + Trace.text());
    }
  }
}
