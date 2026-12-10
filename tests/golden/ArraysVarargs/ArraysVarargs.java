package demo;

public class ArraysVarargs {
    int value;

    static final boolean $assertionsDisabled;

    static {
        boolean t0;
        t0 = !demo.ArraysVarargs.class.desiredAssertionStatus();
        $assertionsDisabled = t0;
    }

    public ArraysVarargs() {
        super();
        return;
    }

    static int sumVarargs(int... values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    static String joinVarargs(String prefix, String... values) {
        StringBuilder builder = new StringBuilder();
        StringBuilder t0 = builder.append(prefix);
        for (String value : values) {
            StringBuilder t1 = builder.append(':');
            StringBuilder t2 = builder.append(value);
        }
        return builder.toString();
    }

    static int[] literal() {
        int[] t0 = new int[] { 3, 1, 4, 1, 5 };
        return t0;
    }

    static int[][] grid(int rows, int cols) {
        int[][] values = new int[rows][cols];
        for (int i = 0; !(i >= rows); i++) {
            for (int j = 0; !(j >= cols); j++) {
                values[i][j] = i * cols + j;
            }
        }
        return values;
    }

    static int[][] jagged(int rows) {
        int[][] values = new int[rows][];
        for (int i = 0; !(i >= rows); i++) {
            values[i] = new int[i + 1];
        }
        return values;
    }

    static int cube(int a, int b, int c) {
        int[][][] values = new int[a][b][c];
        values[0][0][0] = 7;
        return values[0][0][0] + values.length;
    }

    static int spread() {
        int[] t0 = new int[] { 4, 5 };
        int[] extra = t0;
        int[] t1 = new int[] { 1, 2, 3 };
        int t2 = ArraysVarargs.sumVarargs(t1);
        int t3 = t2 + ArraysVarargs.sumVarargs(extra);
        int[] t4 = new int[] { 6, 7 };
        return t3 + ArraysVarargs.sumVarargs(t4);
    }

    static int nonContiguous(int n) {
        int[] values = new int[n];
        values[0] = 1;
        int first = values[0];
        values[1] = 2;
        return first + values[1];
    }

    static int postIncrement(int x) {
        int t0 = x;
        x++;
        int y = t0;
        return y * 10 + x;
    }

    static int arrayPostIncrement(int[] values) {
        int t0 = values[0];
        values[0] = t0 + 1;
        int y = t0;
        return y * 10 + values[0];
    }

    int fieldPostIncrement() {
        int t0 = this.value;
        this.value = t0 + 1;
        int y = t0;
        return y * 10 + this.value;
    }

    static void requirePositive(int n) {
        if (!ArraysVarargs.$assertionsDisabled && n <= 0) {
            throw new AssertionError("negative");
        } else {
            return;
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        int[] t1 = new int[] { 1, 2, 3 };
        t0.println(ArraysVarargs.sumVarargs(t1));
        java.io.PrintStream t2 = System.out;
        int[] t3 = new int[] { 4, 5 };
        t2.println(ArraysVarargs.sumVarargs(t3));
        java.io.PrintStream t4 = System.out;
        String[] t5 = new String[] { "a", "b" };
        t4.println(ArraysVarargs.joinVarargs("v", t5));
        java.io.PrintStream t6 = System.out;
        t6.println(java.util.Arrays.toString(ArraysVarargs.literal()));
        int[][] values = ArraysVarargs.grid(2, 3);
        System.out.println(values[1][2] + values.length);
        int[][] jaggedValues = ArraysVarargs.jagged(3);
        System.out.println(jaggedValues[2].length + jaggedValues[0].length);
        java.io.PrintStream t7 = System.out;
        int t8 = ArraysVarargs.cube(2, 3, 4);
        t7.println(t8 + ArraysVarargs.spread());
        java.io.PrintStream t9 = System.out;
        t9.println(ArraysVarargs.nonContiguous(2));
        java.io.PrintStream t10 = System.out;
        t10.println(ArraysVarargs.postIncrement(5));
        int[] t11 = new int[] { 9 };
        int[] increments = t11;
        java.io.PrintStream t12 = System.out;
        t12.println(ArraysVarargs.arrayPostIncrement(increments));
        ArraysVarargs object = new ArraysVarargs();
        object.value = 7;
        java.io.PrintStream t13 = System.out;
        t13.println(object.fieldPostIncrement());
        ArraysVarargs.requirePositive(1);
        return;
    }
}
