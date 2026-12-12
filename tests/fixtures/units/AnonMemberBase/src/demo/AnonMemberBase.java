package demo;

/**
 * B3: the anonymous class extends a non-static member class. The enclosing
 * instance is implicit in `new Inner(4) { ... }`, so the external-instance
 * argument must not be kept.
 */
public class AnonMemberBase {
    int base = 7;

    class Inner {
        final int seed;

        Inner(int seed) {
            this.seed = seed;
        }

        int value() {
            return seed + base;
        }
    }

    int run(final int k) {
        Inner probe = new Inner(4) {
            @Override
            int value() {
                return super.value() + k;
            }
        };
        return probe.value();
    }

    public static void main(String[] args) {
        System.out.println("A" + new AnonMemberBase().run(3));
    }
}
