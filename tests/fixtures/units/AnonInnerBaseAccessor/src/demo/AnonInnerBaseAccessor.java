package demo;

/**
 * N20: three shapes have no representable fallback and must fail tier 5
 * `StandaloneIllegal`: an anonymous class whose base wants a foreign enclosing
 * instance (`other.new Inner(...) { ... }`), a local class whose base is a
 * non-static member class, and a local class whose constructor head lost an
 * accessor marker (its private base constructor is unreachable from a
 * same-package top-level class).
 */
public class AnonInnerBaseAccessor {
    private class Hidden {
        final int y;

        private Hidden(int y) {
            this.y = y;
        }

        int peek() {
            return y;
        }
    }

    private static class HiddenStatic {
        final int z;

        private HiddenStatic(int z) {
            this.z = z;
        }
    }

    int run(Other other) {
        Other.Inner probe = other.new Inner(3) {
            @Override
            int value() {
                return super.value() + 1;
            }
        };
        return probe.value();
    }

    int unused() {
        class Leak extends Hidden {
            Leak(int y) {
                super(y);
            }
        }
        class LeakStatic extends HiddenStatic {
            LeakStatic(int z) {
                super(z);
            }
        }
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(new AnonInnerBaseAccessor().run(new Other()));
    }
}
