package demo;

public class FoldLocal {
    int base = 10;

    public FoldLocal() {
        super();
        return;
    }

    int run(int add) {
        class Local {
            Local() {
                super();
                return;
            }

            int value() {
                return FoldLocal.this.base + add;
            }
        }
        Local first = new Local();
        Local second = new Local();
        int t0 = first.value();
        return t0 + second.value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("L");
        t0.println(t1.append(new FoldLocal().run(3)).toString());
        return;
    }
}
