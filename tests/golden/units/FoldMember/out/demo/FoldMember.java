package demo;

public class FoldMember {
    static int total;

    static {
        FoldMember.total = 1;
    }

    public FoldMember() {
        super();
        return;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("M");
        t0.println(t1.append(new demo.FoldMember.Inner().boost(5)).toString());
        return;
    }

    static class Inner {
        Inner() {
            super();
            return;
        }

        int boost(int x) {
            class Local {
                Local() {
                    super();
                    return;
                }

                int value() {
                    return x + FoldMember.total;
                }
            }
            return new Local().value();
        }
    }
}
