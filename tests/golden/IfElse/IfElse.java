package demo;

public class IfElse {
    public IfElse() {
        super();
        return;
    }

    static int sign(int n) {
        if (n <= 0) {
            if (n >= 0) {
                return 0;
            } else {
                return -1;
            }
        } else {
            return 1;
        }
    }

    static int classify(int n) {
        int t2;
        if (n < 10) {
            int r_2 = 1;
            int t1 = r_2;
            t2 = t1;
        } else {
            int r = 2;
            int t0 = r;
            t2 = t0;
        }
        int r_3 = t2;
        return r_3;
    }

    static int clamp(int n) {
        int t2;
        int r = n;
        int t0 = r;
        t2 = t0;
        if (!(r <= 100)) {
            r = 100;
            int t1 = r;
            t2 = t1;
        }
        r = t2;
        return r;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(IfElse.sign(5));
        java.io.PrintStream t1 = System.out;
        t1.println(IfElse.sign(-5));
        java.io.PrintStream t2 = System.out;
        t2.println(IfElse.sign(0));
        java.io.PrintStream t3 = System.out;
        t3.println(IfElse.classify(10) + " " + IfElse.classify(9));
        java.io.PrintStream t6 = System.out;
        t6.println(IfElse.clamp(200) + " " + IfElse.clamp(50));
        return;
    }
}
