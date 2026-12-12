package demo;

/**
 * `lcmp` / `fcmp*` / `dcmp*` folded back into source comparisons.
 *
 * <p>javac always pairs the compare opcode with the `if<cond>` that negates the
 * source operator (`a < b` compiles to `fcmpg; ifge`), so the decompiler has to
 * invert the predicate again. The `NaN` rows are the real contract: `cmpg`
 * reports NaN as `1` and `cmpl` as `-1`, so only the mapping that reproduces
 * that sign keeps `<`, `<=`, `>` and `>=` false for NaN. A wrong mapping still
 * prints plausible Java, which is why every operand pair is exercised at run
 * time instead of only locked as text.
 */
public class CompareWide {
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

    /** The `cmpg` + `ifle` shape: `dcmpg` maps this to `!(a <= b)`. */
    static boolean notLe(double a, double b) {
        return !(a <= b);
    }

    /** The `lcmp` shape javac emits for `Long.compare`, as a branch body. */
    static int pick(long a, long b) {
        if (a < b) {
            return -1;
        }
        if (a > b) {
            return 1;
        }
        return 0;
    }

    static String bits(boolean lt, boolean le, boolean gt, boolean ge, boolean eq, boolean ne) {
        return " " + lt + " " + le + " " + gt + " " + ge + " " + eq + " " + ne;
    }

    static void longRow(long a, long b) {
        System.out.println("B|long " + a + " " + b
                + bits(longLt(a, b), longLe(a, b), longGt(a, b),
                        longGe(a, b), longEq(a, b), longNe(a, b))
                + " pick=" + pick(a, b));
    }

    static void floatRow(float a, float b) {
        System.out.println("B|float " + a + " " + b
                + bits(floatLt(a, b), floatLe(a, b), floatGt(a, b),
                        floatGe(a, b), floatEq(a, b), floatNe(a, b)));
    }

    static void doubleRow(double a, double b) {
        System.out.println("B|double " + a + " " + b
                + bits(doubleLt(a, b), doubleLe(a, b), doubleGt(a, b),
                        doubleGe(a, b), doubleEq(a, b), doubleNe(a, b))
                + " notle=" + notLe(a, b));
    }

    public static void main(String[] args) {
        longRow(1L, 2L);
        longRow(2L, 2L);
        longRow(3L, 2L);
        longRow(Long.MIN_VALUE, 0L);
        longRow(0L, Long.MAX_VALUE);
        floatRow(1.0f, 2.0f);
        floatRow(2.0f, 2.0f);
        floatRow(3.0f, 2.0f);
        floatRow(Float.NaN, 2.0f);
        floatRow(2.0f, Float.NaN);
        floatRow(Float.NaN, Float.NaN);
        doubleRow(1.0, 2.0);
        doubleRow(2.0, 2.0);
        doubleRow(3.0, 2.0);
        doubleRow(Double.NaN, 2.0);
        doubleRow(2.0, Double.NaN);
        doubleRow(Double.NaN, Double.NaN);
    }
}
