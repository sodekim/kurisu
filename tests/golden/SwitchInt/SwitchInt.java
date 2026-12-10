package demo;

public class SwitchInt {
    public SwitchInt() {
        super();
        return;
    }

    static int dense(int x) {
        int t3;
        int t6;
        int r = 0;
        int t0 = r;
        t3 = t0;
        switch (x) {
            case 0:
                r = 10;
                int t1 = r;
                t6 = t1;
                break;
            case 1:
                r = 11;
                int t2 = r;
                t3 = t2;
            case 2:
                r = t3;
                r += 2;
                int t4 = r;
                t6 = t4;
                break;
            default:
                r = -1;
                int t5 = r;
                t6 = t5;
        }
        r = t6;
        return r;
    }

    static int shared(int x) {
        switch (x) {
            case 0:
            case 1:
                return 5;
            case 2:
                return 8;
            case 3:
                return 7;
            default:
                return 9;
        }
    }

    static String sparse(int x) {
        switch (x) {
            case 1:
                return "one";
            case 100:
                return "hundred";
            case -7:
                return "minus seven";
            default:
                return "other";
        }
    }

    static int middleDefault(int x) {
        switch (x) {
            case 0:
                return 0;
            default:
                return -1;
            case 2:
                return 2;
        }
    }

    static int noDefault(int x) {
        int t3;
        int r = 0;
        int t0 = r;
        t3 = t0;
        switch (x) {
            case 1:
                r = 1;
                int t1 = r;
                t3 = t1;
                break;
            case 2:
                r = 2;
                int t2 = r;
                t3 = t2;
                break;
        }
        r = t3;
        return r;
    }

    static int emptyCase(int x) {
        int t3;
        int r = 0;
        int t0 = r;
        t3 = t0;
        switch (x) {
            case 0:
                int t1 = r;
                t3 = t1;
                break;
            case 1:
                r = 1;
                int t2 = r;
                t3 = t2;
                break;
            case 2:
                break;
        }
        r = t3;
        return r + 2;
    }

    static int defaultChain(int x) {
        int t2;
        int t5;
        int r = 0;
        int t0 = r;
        t2 = t0;
        switch (x) {
            case 0:
                r = 1;
                int t1 = r;
                t2 = t1;
            default:
                r = t2;
                r += 5;
                int t3 = r;
                t5 = t3;
                break;
            case 3:
                r = 9;
                int t4 = r;
                t5 = t4;
                break;
        }
        r = t5;
        return r;
    }

    static int defaultShared(int x) {
        switch (x) {
            case 0:
                return 1;
            default:
            case 5:
                return 2;
        }
    }

    static int partial(int x) {
        int t2;
        switch (x) {
            case 0:
                int r = 1;
                int t0 = r;
                t2 = t0;
                break;
            case 1:
                int r_2 = 2;
                int t1 = r_2;
                t2 = t1;
                break;
            default:
                return -1;
        }
        int r_3 = t2;
        return r_3 * 10;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(SwitchInt.dense(0) + " " + SwitchInt.dense(1) + " " + SwitchInt.dense(2) + " " + SwitchInt.dense(3));
        java.io.PrintStream t5 = System.out;
        t5.println(SwitchInt.shared(0) + " " + SwitchInt.shared(1) + " " + SwitchInt.shared(2) + " " + SwitchInt.shared(3) + " " + SwitchInt.shared(4));
        java.io.PrintStream t11 = System.out;
        t11.println(SwitchInt.sparse(1) + " " + SwitchInt.sparse(100) + " " + SwitchInt.sparse(-7) + " " + SwitchInt.sparse(5));
        java.io.PrintStream t16 = System.out;
        t16.println(SwitchInt.middleDefault(0) + " " + SwitchInt.middleDefault(2) + " " + SwitchInt.middleDefault(-3));
        java.io.PrintStream t20 = System.out;
        t20.println(SwitchInt.noDefault(1) + " " + SwitchInt.noDefault(2) + " " + SwitchInt.noDefault(3));
        java.io.PrintStream t24 = System.out;
        t24.println(SwitchInt.partial(0) + " " + SwitchInt.partial(1) + " " + SwitchInt.partial(5));
        java.io.PrintStream t28 = System.out;
        t28.println(SwitchInt.emptyCase(0) + " " + SwitchInt.emptyCase(1) + " " + SwitchInt.emptyCase(2) + " " + SwitchInt.emptyCase(9));
        java.io.PrintStream t33 = System.out;
        t33.println(SwitchInt.defaultChain(0) + " " + SwitchInt.defaultChain(3) + " " + SwitchInt.defaultChain(7));
        java.io.PrintStream t37 = System.out;
        t37.println(SwitchInt.defaultShared(0) + " " + SwitchInt.defaultShared(5) + " " + SwitchInt.defaultShared(7));
        return;
    }
}
