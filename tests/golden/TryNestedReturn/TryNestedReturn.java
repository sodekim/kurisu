package demo;

public class TryNestedReturn {
    public TryNestedReturn() {
        super();
        return;
    }

    static int nested(int n) {
        try {
            if (n >= 0) {
                int v1 = n + 1;
                int t2 = v1;
                return t2;
            } else {
                int v0 = -n;
                return v0;
            }
        } catch (IllegalStateException e) {
            int v4 = 7;
            return v4;
        } catch (RuntimeException e_2) {
            int v5 = -1;
            return v5;
        } finally {
            java.io.PrintStream t5 = System.out;
            t5.println(new StringBuilder().append("nested ").append(n).toString());
        }
    }

    static int innerReturn(int n) {
        try {
            if (n != 0) {
                try {
                    int v0 = 10 / n;
                    int t1 = v0;
                    return t1;
                } catch (ArithmeticException e) {
                    int v3 = 0;
                    return v3;
                }
            } else {
                throw new ArithmeticException("zero");
            }
        } catch (RuntimeException e_2) {
            int v4 = -1;
            return v4;
        } finally {
            java.io.PrintStream t4 = System.out;
            t4.println(new StringBuilder().append("inner ").append(n).toString());
        }
    }

    static String multi(int n) {
        try {
            if (n != 1) {
                if (n != 2) {
                    if (n != 3) {
                        String v0 = new StringBuilder().append("ok").append(n).toString();
                        String t1 = v0;
                        return t1;
                    } else {
                        throw new ArithmeticException("three");
                    }
                } else {
                    throw new UnsupportedOperationException("two");
                }
            } else {
                throw new IllegalStateException("one");
            }
        } catch (IllegalStateException e) {
            String v4 = "state";
            return v4;
        } catch (UnsupportedOperationException e_2) {
            String v5 = "unsupported";
            return v5;
        } catch (RuntimeException e_3) {
            String v6 = "runtime";
            return v6;
        } finally {
            java.io.PrintStream t5 = System.out;
            t5.println(new StringBuilder().append("multi ").append(n).toString());
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(TryNestedReturn.nested(3));
        java.io.PrintStream t1 = System.out;
        t1.println(TryNestedReturn.nested(-3));
        java.io.PrintStream t2 = System.out;
        t2.println(TryNestedReturn.innerReturn(5));
        java.io.PrintStream t3 = System.out;
        t3.println(TryNestedReturn.innerReturn(0));
        java.io.PrintStream t4 = System.out;
        t4.println(TryNestedReturn.multi(4));
        java.io.PrintStream t5 = System.out;
        t5.println(TryNestedReturn.multi(1));
        java.io.PrintStream t6 = System.out;
        t6.println(TryNestedReturn.multi(2));
        java.io.PrintStream t7 = System.out;
        t7.println(TryNestedReturn.multi(3));
        return;
    }
}
