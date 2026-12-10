package demo;

public class NestedIf {
    public NestedIf() {
        super();
        return;
    }

    static int nested(int a, int b) {
        int t4;
        if (a <= 0) {
            if (a != 0) {
                int r_4 = 4;
                int t3 = r_4;
                t4 = t3;
            } else {
                int r_3 = 3;
                int t2 = r_3;
                t4 = t2;
            }
        } else {
            if (b <= 0) {
                int r_2 = 2;
                int t1 = r_2;
                t4 = t1;
            } else {
                int r = 1;
                int t0 = r;
                t4 = t0;
            }
        }
        int r_5 = t4;
        return r_5;
    }

    static int localJoin(int a, int b) {
        int t3;
        int r = 0;
        int t0 = r;
        t3 = t0;
        if (!(a <= 0)) {
            if (b <= 0) {
                r = 20;
                int t2 = r;
                t3 = t2;
            } else {
                r = 10;
                int t1 = r;
                t3 = t1;
            }
        }
        r = t3;
        return r;
    }

    static int early(int a) {
        if (a <= 0) {
            return 0;
        } else {
            if (a <= 10) {
                return 12;
            } else {
                return 11;
            }
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(NestedIf.nested(1, 1) + " " + NestedIf.nested(1, 0) + " " + NestedIf.nested(0, 5) + " " + NestedIf.nested(-1, 0));
        java.io.PrintStream t5 = System.out;
        t5.println(NestedIf.localJoin(1, 1) + " " + NestedIf.localJoin(1, 0) + " " + NestedIf.localJoin(0, 1));
        java.io.PrintStream t9 = System.out;
        t9.println(NestedIf.early(20) + " " + NestedIf.early(5) + " " + NestedIf.early(-1));
        return;
    }
}
