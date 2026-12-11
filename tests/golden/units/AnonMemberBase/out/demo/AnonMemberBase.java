package demo;

public class AnonMemberBase {
    int base = 7;

    public AnonMemberBase() {
        super();
        return;
    }

    int run(int k) {
        demo.AnonMemberBase.Inner probe = (demo.AnonMemberBase.Inner) new demo.AnonMemberBase.Inner(4) {
                int value() {
                    return super.value() + k;
                }
            };
        return probe.value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("A");
        t0.println(t1.append(new AnonMemberBase().run(3)).toString());
        return;
    }

    class Inner {
        final int seed;

        Inner(int seed) {
            super();
            this.seed = seed;
            return;
        }

        int value() {
            return this.seed + AnonMemberBase.this.base;
        }
    }
}
