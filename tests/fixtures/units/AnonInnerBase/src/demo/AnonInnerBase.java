package demo;

/**
 * P30: an anonymous class extends a non-static member class. The base
 * constructor takes the enclosing instance first, and -- when the constructor
 * is private -- a trailing accessor marker; both are invisible in
 * {@code new Base(visible) { ... }}.
 */
public class AnonInnerBase {
    int base = 7;

    private class Open {
        final int seed;

        Open(int seed) {
            this.seed = seed;
        }

        int value() {
            return seed + base;
        }
    }

    private class Sealed {
        final int seed;

        private Sealed(int seed) {
            this.seed = seed;
        }

        int value() {
            return seed * 2 + base;
        }
    }

    int run(final int k) {
        Open a = new Open(4) {
            @Override
            int value() {
                return super.value() + k;
            }
        };
        Sealed b = new Sealed(5) {
            @Override
            int value() {
                return super.value() + k;
            }
        };
        return a.value() + b.value();
    }

    public static void main(String[] args) {
        System.out.println("A" + new AnonInnerBase().run(3));
    }
}
