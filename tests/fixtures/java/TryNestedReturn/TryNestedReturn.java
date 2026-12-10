package demo;

public class TryNestedReturn {
    static int nested(int n) {
        try {
            try {
                if (n < 0) {
                    return -n;
                }
                return n + 1;
            } catch (IllegalStateException e) {
                return 7;
            }
        } catch (RuntimeException e) {
            return -1;
        } finally {
            System.out.println("nested " + n);
        }
    }

    static int innerReturn(int n) {
        try {
            if (n == 0) {
                throw new ArithmeticException("zero");
            }
            try {
                return 10 / n;
            } catch (ArithmeticException e) {
                return 0;
            }
        } catch (RuntimeException e) {
            return -1;
        } finally {
            System.out.println("inner " + n);
        }
    }

    static String multi(int n) {
        try {
            if (n == 1) {
                throw new IllegalStateException("one");
            }
            if (n == 2) {
                throw new UnsupportedOperationException("two");
            }
            if (n == 3) {
                throw new ArithmeticException("three");
            }
            return "ok" + n;
        } catch (IllegalStateException e) {
            return "state";
        } catch (UnsupportedOperationException e) {
            return "unsupported";
        } catch (RuntimeException e) {
            return "runtime";
        } finally {
            System.out.println("multi " + n);
        }
    }

    public static void main(String[] args) {
        System.out.println(nested(3));
        System.out.println(nested(-3));
        System.out.println(innerReturn(5));
        System.out.println(innerReturn(0));
        System.out.println(multi(4));
        System.out.println(multi(1));
        System.out.println(multi(2));
        System.out.println(multi(3));
    }
}
