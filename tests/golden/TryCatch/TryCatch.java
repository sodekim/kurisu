package demo;

public class TryCatch {
    public TryCatch() {
        super();
        return;
    }

    static int typed(int n) {
        try {
            if (n >= 0) {
                int t0 = n * 2;
                return t0;
            } else {
                throw new ArithmeticException("negative");
            }
        } catch (ArithmeticException e) {
            return -1;
        }
    }

    static String multi(int n) {
        try {
            if (n != 0) {
                if (n >= 0) {
                    String t0 = new StringBuilder().append("ok").append(n).toString();
                    return t0;
                } else {
                    throw new IllegalArgumentException("negative");
                }
            } else {
                throw new IllegalStateException("zero");
            }
        } catch (IllegalStateException | IllegalArgumentException e) {
            return e.getMessage();
        }
    }

    static int ordered(int n) {
        try {
            if (n != 1) {
                if (n != 2) {
                    int t0 = 10 / n;
                    return t0;
                } else {
                    throw new UnsupportedOperationException("two");
                }
            } else {
                throw new ArithmeticException("one");
            }
        } catch (ArithmeticException e) {
            return 100;
        } catch (RuntimeException e_2) {
            return 200;
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(TryCatch.typed(3));
        java.io.PrintStream t1 = System.out;
        t1.println(TryCatch.typed(-3));
        java.io.PrintStream t2 = System.out;
        t2.println(TryCatch.multi(1));
        java.io.PrintStream t3 = System.out;
        t3.println(TryCatch.multi(0));
        java.io.PrintStream t4 = System.out;
        t4.println(TryCatch.multi(-1));
        java.io.PrintStream t5 = System.out;
        t5.println(TryCatch.ordered(1));
        java.io.PrintStream t6 = System.out;
        t6.println(TryCatch.ordered(2));
        java.io.PrintStream t7 = System.out;
        t7.println(TryCatch.ordered(5));
        return;
    }
}
