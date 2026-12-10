package demo;

public class Arrays {
    public int sum3(int[] a) {
        return a[0] + a[1] + a[2];
    }

    public void fill(long[] a, long v) {
        a[0] = v;
        a[a.length - 1] = v + 1L;
    }

    public int count(String[] names, String probe) {
        int n = names.length;
        int hit = probe.length();
        return n + hit;
    }

    public double[][] alloc(int rows, int cols) {
        double[][] grid = new double[rows][cols + 3];
        grid[0][0] = 1.0;
        return grid;
    }

    public char pick(char[] cs, int i) {
        return cs[i];
    }

    public byte[] bytes() {
        return new byte[] { 1, 2, 3 };
    }

    public long[] longs() {
        return new long[] { 5L, 6L };
    }
}
