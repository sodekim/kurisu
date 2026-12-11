package edge;

public class TryFinally {
    public static int simple(int x) {
        try {
            return 10 / x;
        } finally {
            System.out.print("");
        }
    }

    public static int nested(int x) {
        try {
            try {
                return x + 1;
            } finally {
                x += 2;
            }
        } catch (ArithmeticException e) {
            return -1;
        } finally {
            x += 3;
        }
    }

    public static void both(int x) {
        try {
            if (x == 0) {
                throw new IllegalArgumentException("zero");
            }
            System.out.println(x);
        } catch (IllegalArgumentException e) {
            System.out.println(e.getMessage());
        } finally {
            System.out.println("done");
        }
    }

    public static int loop(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            try {
                if (i == 3) {
                    continue;
                }
                if (i == 5) {
                    break;
                }
                sum += i;
            } finally {
                sum++;
            }
        }
        return sum;
    }
}
