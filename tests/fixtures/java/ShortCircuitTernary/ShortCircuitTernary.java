package demo;

public class ShortCircuitTernary {
    static int andReturn(int a, int b) {
        if (a > 0 && b > 0) {
            return 1;
        }
        return 0;
    }

    static int orElse(int a, int b) {
        int r;
        if (a > 0 || b > 0) {
            r = 1;
        } else {
            r = 2;
        }
        return r;
    }

    static int pick(boolean c, int a, int b) {
        return c ? a : b;
    }

    static String label(int n) {
        return n > 0 ? "pos" : "nonpos";
    }

    static int nestedTernary(int n) {
        return n > 0 ? (n > 10 ? 2 : 1) : 0;
    }

    public static void main(String[] args) {
        System.out.println(andReturn(1, 1) + " " + andReturn(1, 0) + " "
                + andReturn(0, 1) + " " + andReturn(0, 0));
        System.out.println(orElse(1, 0) + " " + orElse(0, 1) + " " + orElse(0, 0));
        System.out.println(pick(true, 3, 4) + " " + pick(false, 3, 4));
        System.out.println(label(2) + " " + label(-2));
        System.out.println(nestedTernary(20) + " " + nestedTernary(5) + " "
                + nestedTernary(-5));
    }
}
