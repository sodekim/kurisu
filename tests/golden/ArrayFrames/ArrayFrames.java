package demo;

public class ArrayFrames {
    public ArrayFrames() {
        super();
        return;
    }

    static int[] nullOrParam(boolean p0, int[] p1) {
        int[] t0;
        t0 = !p0 ? p1 : null;
        int[] v0 = t0;
        return v0;
    }

    static String[] stringOrParam(boolean p0, String[] p1) {
        String[] t0;
        t0 = !p0 ? p1 : null;
        String[] v0 = t0;
        return v0;
    }

    static String[][] grid(int p0) {
        String[][] v0 = new String[p0][];
        for (int v1 = 0; !(v1 >= p0); v1++) {
            v0[v1] = new String[v1 + 1];
        }
        return v0;
    }

    static int castElement(Object p0) {
        int[] v0 = (int[]) (int[]) p0;
        return v0.length;
    }

    public static void main(String[] p0) {
        int t4;
        int t7;
        int t10;
        int[] t0 = new int[] { 1, 2, 3 };
        int[] v0 = t0;
        String[] t1 = new String[] { "a", "b" };
        String[] v1 = t1;
        int[] v2 = ArrayFrames.nullOrParam(true, v0);
        int[] v3 = ArrayFrames.nullOrParam(false, v0);
        java.io.PrintStream t2 = System.out;
        StringBuilder t3 = new StringBuilder();
        t4 = v2 != null ? v2.length : -1;
        t2.println(t3.append(t4).append(" ").append(v3.length).toString());
        String[] v4 = ArrayFrames.stringOrParam(true, v1);
        String[] v5 = ArrayFrames.stringOrParam(false, v1);
        java.io.PrintStream t5 = System.out;
        StringBuilder t6 = new StringBuilder();
        t7 = v4 != null ? v4.length : -1;
        t5.println(t6.append(t7).append(" ").append(v5.length).toString());
        String[][] v6 = ArrayFrames.grid(2);
        java.io.PrintStream t8 = System.out;
        StringBuilder t9 = new StringBuilder().append(v6[1].length).append(" ");
        t10 = v6[0][0] != null ? 0 : -1;
        t8.println(t9.append(t10).toString());
        java.io.PrintStream t11 = System.out;
        t11.println(ArrayFrames.castElement(v0));
        return;
    }
}
