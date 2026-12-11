package edge;

public class Arrays {
    public static int sum(int[] values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    public static int[][] matrix(int rows, int cols) {
        int[][] grid = new int[rows][cols];
        for (int i = 0; i < rows; i++) {
            for (int j = 0; j < cols; j++) {
                grid[i][j] = i * j;
            }
        }
        return grid;
    }

    public static int[][] partial(int rows) {
        int[][] grid = new int[rows][];
        for (int i = 0; i < rows; i++) {
            grid[i] = new int[i + 1];
        }
        return grid;
    }

    public static String join(String... parts) {
        StringBuilder builder = new StringBuilder();
        for (String part : parts) {
            builder.append(part);
        }
        return builder.toString();
    }

    public static Object[] objects(int n) {
        Object[] values = new Object[n];
        values[0] = "first";
        values[n - 1] = Integer.valueOf(n);
        return values;
    }
}
