package edge;

public class IfElse {
    public static int nested(int a, int b, int c) {
        if (a > 0) {
            if (b > 0) {
                return 1;
            } else if (c > 0) {
                return 2;
            } else {
                return 3;
            }
        } else if (b > 0) {
            return 4;
        }
        return 5;
    }

    public static boolean shortCircuit(boolean a, boolean b, boolean c) {
        return a && b || c;
    }

    public static int ternary(int a, int b, boolean pick) {
        return pick ? a : b;
    }

    public static int compare(int a, int b) {
        if (a < b) {
            return -1;
        } else if (a > b) {
            return 1;
        }
        return 0;
    }
}
