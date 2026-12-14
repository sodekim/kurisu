package demo;

public class AnonInnerBase {
    int base = 7;

    public AnonInnerBase() {
        super();
        return;
    }

    int run(int k) {
        demo.AnonInnerBase.Open a = new demo.AnonInnerBase.Open(4) {
                @Override
                int value() {
                    return super.value() + k;
                }
            };
        demo.AnonInnerBase.Sealed b = new demo.AnonInnerBase.Sealed(5) {
                @Override
                int value() {
                    return super.value() + k;
                }
            };
        int t0 = a.value();
        return t0 + b.value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("A");
        t0.println(t1.append(new AnonInnerBase().run(3)).toString());
        return;
    }

    private class Open {
        final int seed;

        Open(int seed) {
            super();
            this.seed = seed;
            return;
        }

        int value() {
            return this.seed + AnonInnerBase.this.base;
        }
    }

    private class Sealed {
        final int seed;

        private Sealed(int seed) {
            super();
            this.seed = seed;
            return;
        }

        int value() {
            return this.seed * 2 + AnonInnerBase.this.base;
        }
    }
}
