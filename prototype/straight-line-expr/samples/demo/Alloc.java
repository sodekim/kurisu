package demo;

public class Alloc {
    public StringBuilder builder(String a, int n) {
        StringBuilder sb = new StringBuilder(a);
        sb.append(n).append('!');
        return sb;
    }

    public Object freshPair() {
        Object[] pair = new Object[] { "a", Integer.valueOf(2) };
        return pair[0];
    }

    public Point point(int x, int y) {
        Point p = new Point(x, y);
        return p;
    }

    public int[] grid(int n) {
        int[] row = new int[n];
        row[0] = n;
        return row;
    }

    public int[][] matrix(int n) {
        int[][] m = new int[n][n + 1];
        m[0][0] = 1;
        return m;
    }
}
