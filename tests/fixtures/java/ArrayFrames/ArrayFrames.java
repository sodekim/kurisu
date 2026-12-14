package demo;

public class ArrayFrames {
    static int[] nullOrParam(boolean flag, int[] values) {
        int[] local = flag ? null : values;
        return local;
    }

    static String[] stringOrParam(boolean flag, String[] values) {
        String[] local = flag ? null : values;
        return local;
    }

    static String[][] grid(int rows) {
        String[][] values = new String[rows][];
        for (int i = 0; i < rows; i++) {
            values[i] = new String[i + 1];
        }
        return values;
    }

    static int castElement(Object value) {
        int[] array = (int[]) value;
        return array.length;
    }

    public static void main(String[] args) {
        int[] source = new int[] { 1, 2, 3 };
        String[] names = new String[] { "a", "b" };
        int[] a = nullOrParam(true, source);
        int[] b = nullOrParam(false, source);
        System.out.println((a == null ? -1 : a.length) + " " + b.length);
        String[] c = stringOrParam(true, names);
        String[] d = stringOrParam(false, names);
        System.out.println((c == null ? -1 : c.length) + " " + d.length);
        String[][] grid = grid(2);
        System.out.println(grid[1].length + " " + (grid[0][0] == null ? -1 : 0));
        System.out.println(castElement(source));
    }
}
