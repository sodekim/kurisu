package demo;

public class ShortCircuitTernary {
    public ShortCircuitTernary() {
        super();
        return;
    }

    static int andReturn(int a, int b) {
        if (a > 0 && b > 0) {
            return 1;
        } else {
            return 0;
        }
    }

    static int orElse(int a, int b) {
        int t2;
        if (a > 0 || b > 0) {
            int r = 1;
            int t0 = r;
            t2 = t0;
        } else {
            int r_2 = 2;
            int t1 = r_2;
            t2 = t1;
        }
        int r_3 = t2;
        return r_3;
    }

    static int pick(boolean c, int a, int b) {
        return !c ? b : a;
    }

    static String label(int n) {
        return n <= 0 ? "nonpos" : "pos";
    }

    static int nestedTernary(int n) {
        return n <= 0 ? 0 : n <= 10 ? 1 : 2;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(ShortCircuitTernary.andReturn(1, 1) + " " + ShortCircuitTernary.andReturn(1, 0) + " " + ShortCircuitTernary.andReturn(0, 1) + " " + ShortCircuitTernary.andReturn(0, 0));
        java.io.PrintStream t5 = System.out;
        t5.println(ShortCircuitTernary.orElse(1, 0) + " " + ShortCircuitTernary.orElse(0, 1) + " " + ShortCircuitTernary.orElse(0, 0));
        java.io.PrintStream t9 = System.out;
        t9.println(ShortCircuitTernary.pick(true, 3, 4) + " " + ShortCircuitTernary.pick(false, 3, 4));
        java.io.PrintStream t12 = System.out;
        t12.println(ShortCircuitTernary.label(2) + " " + ShortCircuitTernary.label(-2));
        java.io.PrintStream t15 = System.out;
        t15.println(ShortCircuitTernary.nestedTernary(20) + " " + ShortCircuitTernary.nestedTernary(5) + " " + ShortCircuitTernary.nestedTernary(-5));
        return;
    }
}
