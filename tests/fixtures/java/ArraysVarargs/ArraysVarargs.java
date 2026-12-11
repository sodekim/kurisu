package demo;

public class ArraysVarargs {
    int value;

    static int sumVarargs(int... values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    static String joinVarargs(String prefix, String... values) {
        StringBuilder builder = new StringBuilder();
        builder.append(prefix);
        for (String value : values) {
            builder.append(':');
            builder.append(value);
        }
        return builder.toString();
    }

    static int[] literal() {
        return new int[] { 3, 1, 4, 1, 5 };
    }

    static int[][] grid(int rows, int cols) {
        int[][] values = new int[rows][cols];
        for (int i = 0; i < rows; i++) {
            for (int j = 0; j < cols; j++) {
                values[i][j] = i * cols + j;
            }
        }
        return values;
    }

    static int[][] jagged(int rows) {
        int[][] values = new int[rows][];
        for (int i = 0; i < rows; i++) {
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
        int[] extra = new int[] { 4, 5 };
        return sumVarargs(1, 2, 3) + sumVarargs(extra) + sumVarargs(new int[] { 6, 7 });
    }

    static int nonContiguous(int n) {
        int[] values = new int[n];
        values[0] = 1;
        int first = values[0];
        values[1] = 2;
        return first + values[1];
    }

    static int postIncrement(int x) {
        int y = x++;
        return y * 10 + x;
    }

    static int arrayPostIncrement(int[] values) {
        int y = values[0]++;
        return y * 10 + values[0];
    }

    int fieldPostIncrement() {
        int y = value++;
        return y * 10 + value;
    }

    static void requirePositive(int n) {
        assert n > 0 : "negative";
    }

    public static void main(String[] args) {
        System.out.println(sumVarargs(1, 2, 3));
        System.out.println(sumVarargs(new int[] { 4, 5 }));
        System.out.println(joinVarargs("v", "a", "b"));
        System.out.println(java.util.Arrays.toString(literal()));
        int[][] values = grid(2, 3);
        System.out.println(values[1][2] + values.length);
        int[][] jaggedValues = jagged(3);
        System.out.println(jaggedValues[2].length + jaggedValues[0].length);
        System.out.println(cube(2, 3, 4) + spread());
        System.out.println(nonContiguous(2));
        System.out.println(postIncrement(5));
        int[] increments = { 9 };
        System.out.println(arrayPostIncrement(increments));
        ArraysVarargs object = new ArraysVarargs();
        object.value = 7;
        System.out.println(object.fieldPostIncrement());
        requirePositive(1);
    }
}
