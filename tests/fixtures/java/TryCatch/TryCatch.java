package demo;

public class TryCatch {
    static int typed(int n) {
        try {
            if (n < 0) {
                throw new ArithmeticException("negative");
            }
            return n * 2;
        } catch (ArithmeticException e) {
            return -1;
        }
    }

    static String multi(int n) {
        try {
            if (n == 0) {
                throw new IllegalStateException("zero");
            }
            if (n < 0) {
                throw new IllegalArgumentException("negative");
            }
            return "ok" + n;
        } catch (IllegalStateException | IllegalArgumentException e) {
            return e.getMessage();
        }
    }

    static int ordered(int n) {
        try {
            if (n == 1) {
                throw new ArithmeticException("one");
            }
            if (n == 2) {
                throw new UnsupportedOperationException("two");
            }
            return 10 / n;
        } catch (ArithmeticException e) {
            return 100;
        } catch (RuntimeException e) {
            return 200;
        }
    }

    public static void main(String[] args) {
        System.out.println(typed(3));
        System.out.println(typed(-3));
        System.out.println(multi(1));
        System.out.println(multi(0));
        System.out.println(multi(-1));
        System.out.println(ordered(1));
        System.out.println(ordered(2));
        System.out.println(ordered(5));
    }
}
