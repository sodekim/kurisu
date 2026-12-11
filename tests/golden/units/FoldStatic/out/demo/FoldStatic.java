package demo;

public class FoldStatic {
    static int base;

    static {
        FoldStatic.base = 5;
    }

    public FoldStatic() {
        super();
        return;
    }

    static int run(int a) {
        Runnable probe = (Runnable) new Runnable() {
                public void run() {
                    java.io.PrintStream t0 = System.out;
                    t0.println(new StringBuilder().append("static ").append(a + FoldStatic.base).toString());
                    return;
                }
            };
        probe.run();
        class Local {
            Local() {
                super();
                return;
            }

            int value() {
                return a + FoldStatic.base;
            }
        }
        return new Local().value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("S");
        t0.println(t1.append(FoldStatic.run(7)).toString());
        return;
    }
}
