package demo;

/**
 * The second top-level of P12's unit: its own output root with a member class
 * folded in, so the jar produces more than one file and the write plan has to
 * order them.
 */
public class TreeSecond {
    static final int BASE = 2;

    static class Inner {
        int twice(final int x) {
            return x * BASE;
        }
    }

    int run(final int x) {
        return new Inner().twice(x) + BASE;
    }
}
