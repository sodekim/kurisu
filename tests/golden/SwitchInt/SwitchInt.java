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
                int r_2 = 10;
                int t1 = r_2;
                t6 = t1;
                break;
            case 1:
                int r_3 = 11;
                int t2 = r_3;
                t3 = t2;
            case 2:
                int r_4 = t3;
                int r_5 = r_4 + 2;
                int t4 = r_5;
                t6 = t4;
                break;
            default:
                int r_6 = -1;
                int t5 = r_6;
                t6 = t5;
        }
        int r_7 = t6;
        return r_7;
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
                int r_2 = 1;
                int t1 = r_2;
                t3 = t1;
                break;
            case 2:
                int r_3 = 2;
                int t2 = r_3;
                t3 = t2;
                break;
        }
        int r_4 = t3;
        return r_4;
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
                int r_2 = 1;
                int t2 = r_2;
                t3 = t2;
                break;
            case 2:
                break;
        }
        int r_3 = t3;
        return r_3 + 2;
    }

    static int defaultChain(int x) {
        int t2;
        int t5;
        int r = 0;
        int t0 = r;
        t2 = t0;
        switch (x) {
            case 0:
                int r_2 = 1;
                int t1 = r_2;
                t2 = t1;
            default:
                int r_3 = t2;
                int r_4 = r_3 + 5;
                int t3 = r_4;
                t5 = t3;
                break;
            case 3:
                int r_5 = 9;
                int t4 = r_5;
                t5 = t4;
                break;
        }
        int r_6 = t5;
        return r_6;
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
        StringBuilder t1 = new StringBuilder();
        StringBuilder t2 = t1.append(SwitchInt.dense(0)).append(" ");
        StringBuilder t3 = t2.append(SwitchInt.dense(1)).append(" ");
        StringBuilder t4 = t3.append(SwitchInt.dense(2)).append(" ");
        t0.println(t4.append(SwitchInt.dense(3)).toString());
        java.io.PrintStream t5 = System.out;
        StringBuilder t6 = new StringBuilder();
        StringBuilder t7 = t6.append(SwitchInt.shared(0)).append(" ");
        StringBuilder t8 = t7.append(SwitchInt.shared(1)).append(" ");
        StringBuilder t9 = t8.append(SwitchInt.shared(2)).append(" ");
        StringBuilder t10 = t9.append(SwitchInt.shared(3)).append(" ");
        t5.println(t10.append(SwitchInt.shared(4)).toString());
        java.io.PrintStream t11 = System.out;
        StringBuilder t12 = new StringBuilder();
        StringBuilder t13 = t12.append(SwitchInt.sparse(1)).append(" ");
        StringBuilder t14 = t13.append(SwitchInt.sparse(100)).append(" ");
        StringBuilder t15 = t14.append(SwitchInt.sparse(-7)).append(" ");
        t11.println(t15.append(SwitchInt.sparse(5)).toString());
        java.io.PrintStream t16 = System.out;
        StringBuilder t17 = new StringBuilder();
        StringBuilder t18 = t17.append(SwitchInt.middleDefault(0)).append(" ");
        StringBuilder t19 = t18.append(SwitchInt.middleDefault(2)).append(" ");
        t16.println(t19.append(SwitchInt.middleDefault(-3)).toString());
        java.io.PrintStream t20 = System.out;
        StringBuilder t21 = new StringBuilder();
        StringBuilder t22 = t21.append(SwitchInt.noDefault(1)).append(" ");
        StringBuilder t23 = t22.append(SwitchInt.noDefault(2)).append(" ");
        t20.println(t23.append(SwitchInt.noDefault(3)).toString());
        java.io.PrintStream t24 = System.out;
        StringBuilder t25 = new StringBuilder();
        StringBuilder t26 = t25.append(SwitchInt.partial(0)).append(" ");
        StringBuilder t27 = t26.append(SwitchInt.partial(1)).append(" ");
        t24.println(t27.append(SwitchInt.partial(5)).toString());
        java.io.PrintStream t28 = System.out;
        StringBuilder t29 = new StringBuilder();
        StringBuilder t30 = t29.append(SwitchInt.emptyCase(0)).append(" ");
        StringBuilder t31 = t30.append(SwitchInt.emptyCase(1)).append(" ");
        StringBuilder t32 = t31.append(SwitchInt.emptyCase(2)).append(" ");
        t28.println(t32.append(SwitchInt.emptyCase(9)).toString());
        java.io.PrintStream t33 = System.out;
        StringBuilder t34 = new StringBuilder();
        StringBuilder t35 = t34.append(SwitchInt.defaultChain(0)).append(" ");
        StringBuilder t36 = t35.append(SwitchInt.defaultChain(3)).append(" ");
        t33.println(t36.append(SwitchInt.defaultChain(7)).toString());
        java.io.PrintStream t37 = System.out;
        StringBuilder t38 = new StringBuilder();
        StringBuilder t39 = t38.append(SwitchInt.defaultShared(0)).append(" ");
        StringBuilder t40 = t39.append(SwitchInt.defaultShared(5)).append(" ");
        t37.println(t40.append(SwitchInt.defaultShared(7)).toString());
        return;
    }
}
