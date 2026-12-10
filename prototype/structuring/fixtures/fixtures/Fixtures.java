package fixtures;

/** Grammar fixtures for wayfinder #16. Int-only, void, traced. */
public final class Fixtures {
  private Fixtures() {}

  static void diamond(int p) {
    if (p > 0) {
      Trace.add(1);
    } else {
      Trace.add(2);
    }
    Trace.add(9);
  }

  static void noElse(int p) {
    if (p == 0) {
      Trace.add(1);
    }
    Trace.add(9);
  }

  static void nestedIf(int p, int q) {
    if (p > 0) {
      if (q > 0) {
        Trace.add(1);
      } else {
        Trace.add(2);
      }
    } else {
      Trace.add(3);
    }
    Trace.add(9);
  }

  static void whileLoop(int n) {
    int i = 0;
    while (i < n) {
      Trace.add(i);
      i++;
    }
    Trace.add(99);
  }

  static void doWhile(int n) {
    int i = 0;
    do {
      Trace.add(i);
      i++;
    } while (i < n);
    Trace.add(99);
  }

  static void forLoop(int n) {
    for (int i = 0; i < n; i++) {
      if (i == 2) {
        continue;
      }
      if (i > 5) {
        break;
      }
      Trace.add(i);
    }
    Trace.add(99);
  }

  static void switchFall(int k) {
    switch (k) {
      case 0:
        Trace.add(10);
      case 1:
        Trace.add(20);
        break;
      case 2:
        Trace.add(30);
        break;
      default:
        Trace.add(40);
    }
    Trace.add(99);
  }

  static void nestedLabeled(int n) {
    outer:
    for (int i = 0; i < n; i++) {
      for (int j = 0; j < n; j++) {
        if (i + j == 2) {
          continue outer;
        }
        if (i * j > 3) {
          break outer;
        }
        Trace.add(i * 10 + j);
      }
    }
    Trace.add(99);
  }
}
