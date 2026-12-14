package demo;

public class CompareWide {
    public CompareWide() {
        super();
        return;
    }

    static boolean longLt(long a, long b) {
        return a < b;
    }

    static boolean longLe(long a, long b) {
        return a <= b;
    }

    static boolean longGt(long a, long b) {
        return a > b;
    }

    static boolean longGe(long a, long b) {
        return a >= b;
    }

    static boolean longEq(long a, long b) {
        return a == b;
    }

    static boolean longNe(long a, long b) {
        return a != b;
    }

    static boolean floatLt(float a, float b) {
        return a < b;
    }

    static boolean floatLe(float a, float b) {
        return a <= b;
    }

    static boolean floatGt(float a, float b) {
        return a > b;
    }

    static boolean floatGe(float a, float b) {
        return a >= b;
    }

    static boolean floatEq(float a, float b) {
        return a == b;
    }

    static boolean floatNe(float a, float b) {
        return a != b;
    }

    static boolean doubleLt(double a, double b) {
        return a < b;
    }

    static boolean doubleLe(double a, double b) {
        return a <= b;
    }

    static boolean doubleGt(double a, double b) {
        return a > b;
    }

    static boolean doubleGe(double a, double b) {
        return a >= b;
    }

    static boolean doubleEq(double a, double b) {
        return a == b;
    }

    static boolean doubleNe(double a, double b) {
        return a != b;
    }

    static boolean notLe(double a, double b) {
        return !(a <= b);
    }

    static int pick(long a, long b) {
        if (a >= b) {
            if (a <= b) {
                return 0;
            } else {
                return 1;
            }
        } else {
            return -1;
        }
    }

    static String bits(boolean lt, boolean le, boolean gt, boolean ge, boolean eq, boolean ne) {
        return new StringBuilder().append(" ").append(lt).append(" ").append(le).append(" ").append(gt).append(" ").append(ge).append(" ").append(eq).append(" ").append(ne).toString();
    }

    static void longRow(long a, long b) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("B|long ").append(a).append(" ").append(b);
        boolean t2 = CompareWide.longLt(a, b);
        boolean t3 = CompareWide.longLe(a, b);
        boolean t4 = CompareWide.longGt(a, b);
        boolean t5 = CompareWide.longGe(a, b);
        boolean t6 = CompareWide.longEq(a, b);
        StringBuilder t7 = t1.append(CompareWide.bits(t2, t3, t4, t5, t6, CompareWide.longNe(a, b))).append(" pick=");
        t0.println(t7.append(CompareWide.pick(a, b)).toString());
        return;
    }

    static void floatRow(float a, float b) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("B|float ").append(a).append(" ").append(b);
        boolean t2 = CompareWide.floatLt(a, b);
        boolean t3 = CompareWide.floatLe(a, b);
        boolean t4 = CompareWide.floatGt(a, b);
        boolean t5 = CompareWide.floatGe(a, b);
        boolean t6 = CompareWide.floatEq(a, b);
        t0.println(t1.append(CompareWide.bits(t2, t3, t4, t5, t6, CompareWide.floatNe(a, b))).toString());
        return;
    }

    static void doubleRow(double a, double b) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("B|double ").append(a).append(" ").append(b);
        boolean t2 = CompareWide.doubleLt(a, b);
        boolean t3 = CompareWide.doubleLe(a, b);
        boolean t4 = CompareWide.doubleGt(a, b);
        boolean t5 = CompareWide.doubleGe(a, b);
        boolean t6 = CompareWide.doubleEq(a, b);
        StringBuilder t7 = t1.append(CompareWide.bits(t2, t3, t4, t5, t6, CompareWide.doubleNe(a, b))).append(" notle=");
        t0.println(t7.append(CompareWide.notLe(a, b)).toString());
        return;
    }

    public static void main(String[] args) {
        CompareWide.longRow(1L, 2L);
        CompareWide.longRow(2L, 2L);
        CompareWide.longRow(3L, 2L);
        CompareWide.longRow(-9223372036854775808L, 0L);
        CompareWide.longRow(0L, 9223372036854775807L);
        CompareWide.floatRow(1.0f, 2.0f);
        CompareWide.floatRow(2.0f, 2.0f);
        CompareWide.floatRow(3.0f, 2.0f);
        CompareWide.floatRow(Float.NaN, 2.0f);
        CompareWide.floatRow(2.0f, Float.NaN);
        CompareWide.floatRow(Float.NaN, Float.NaN);
        CompareWide.doubleRow(1.0, 2.0);
        CompareWide.doubleRow(2.0, 2.0);
        CompareWide.doubleRow(3.0, 2.0);
        CompareWide.doubleRow(Double.NaN, 2.0);
        CompareWide.doubleRow(2.0, Double.NaN);
        CompareWide.doubleRow(Double.NaN, Double.NaN);
        return;
    }
}
