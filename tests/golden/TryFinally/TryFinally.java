package demo;

public class TryFinally {
    public TryFinally() {
        super();
        return;
    }

    static int ret(int n) {
        try {
            int v0 = n + 1;
            return v0;
        } finally {
            java.io.PrintStream t1 = System.out;
            t1.println(new StringBuilder().append("ret ").append(n).toString());
        }
    }

    static int fallthrough(int n) {
        int r = 0;
        try {
            r = n * 2;
            return r;
        } finally {
            java.io.PrintStream t1 = System.out;
            t1.println(new StringBuilder().append("fall ").append(r).toString());
        }
    }

    static void loopExits(int n) {
        for (int i = 0; !(i >= n); i = i + 1) {
            try {
                if (i != 1) {
                    if (i != 3) {
                        java.io.PrintStream t2 = System.out;
                        t2.println(new StringBuilder().append("i=").append(i).toString());
                    } else {
                        break;
                    }
                } else {
                }
            } finally {
                java.io.PrintStream t4 = System.out;
                t4.println(new StringBuilder().append("fin ").append(i).toString());
            }
        }
        return;
    }

    static int thrower(int n) {
        try {
            try {
                if (n >= 0) {
                    int v0 = n;
                    java.io.PrintStream t0 = System.out;
                    t0.println(new StringBuilder().append("inner ").append(n).toString());
                    return v0;
                } else {
                    throw new IllegalArgumentException("neg");
                }
            } catch (Throwable v1) {
                java.io.PrintStream t2 = System.out;
                t2.println(new StringBuilder().append("inner ").append(n).toString());
                throw v1;
            }
        } finally {
            java.io.PrintStream t3 = System.out;
            t3.println(new StringBuilder().append("outer ").append(n).toString());
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(TryFinally.ret(1));
        java.io.PrintStream t1 = System.out;
        t1.println(TryFinally.fallthrough(3));
        TryFinally.loopExits(5);
        java.io.PrintStream t2 = System.out;
        t2.println(TryFinally.thrower(7));
        try {
            java.io.PrintStream t3 = System.out;
            t3.println(TryFinally.thrower(-7));
        } catch (IllegalArgumentException e) {
            java.io.PrintStream t4 = System.out;
            t4.println(e.getMessage());
        }
        return;
    }
}
