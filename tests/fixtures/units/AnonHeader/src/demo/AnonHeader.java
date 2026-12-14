package demo;

/**
 * B7, anonymous side: the `for` initializer slot was invisible to the call-site
 * walk, so an anonymous class built there had no use site at all and was written
 * as a standalone top-level class instead of being inlined (ADR 0015 §6).
 */
public class AnonHeader {
    interface Base {
        int value();
    }

    static int run(final int k) {
        int sum = 0;
        for (int i = new Base() {
            public int value() {
                return k;
            }
        }.value(); i < 12; i++) {
            sum += i;
        }
        return sum;
    }

    public static void main(String[] args) {
        System.out.println(run(3));
    }
}
