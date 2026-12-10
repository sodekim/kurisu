package demo;

public class SyncLoopReturn {
    private final Object lock = new Object();

    private int n;

    public SyncLoopReturn() {
        super();
        return;
    }

    int breakExit(int limit) {
        int s = 0;
        Object t0 = this.lock;
        synchronized (t0) {
            int i = 0;
            while (!(i >= 10)) {
                if (i != limit) {
                    s = s + i;
                    i = i + 1;
                    continue;
                } else {
                    break;
                }
            }
        }
        return s;
    }

    int continueLoop(int skip) {
        int s = 0;
        Object t0 = this.lock;
        synchronized (t0) {
            int i = 0;
            while (!(i >= 10)) {
                if (i != skip) {
                    s = s + i;
                } else {
                }
                i = i + 1;
            }
        }
        return s;
    }

    int earlyReturn(int limit) {
        Object t0 = this.lock;
        synchronized (t0) {
            int i = 0;
            while (!(i >= 10)) {
                if (i != limit) {
                    this.n = this.n + 1;
                    i = i + 1;
                    continue;
                } else {
                    int t1 = this.n + i;
                    return t1;
                }
            }
        }
        return -1;
    }

    int returnAfterLoop(int limit) {
        int s = 0;
        Object t0 = this.lock;
        synchronized (t0) {
            int i = 0;
            while (!(i >= limit)) {
                s = s + i;
                i = i + 1;
            }
        }
        return s;
    }

    int nestedLoops(int columns) {
        int s = 0;
        synchronized (this) {
            int i = 0;
            while (!(i >= 5)) {
                int j = 0;
                while (!(j >= columns)) {
                    if (j != 2) {
                        s = s + (i + j);
                        j = j + 1;
                        continue;
                    } else {
                        break;
                    }
                }
                if (i != 3) {
                    i = i + 1;
                    continue;
                } else {
                    break;
                }
            }
        }
        return s;
    }

    int paramLock(Object o, int limit) {
        synchronized (o) {
            int i = 0;
            while (!(i >= limit)) {
                if (i != 2) {
                    i = i + 1;
                    continue;
                } else {
                    int t0 = i;
                    return t0;
                }
            }
        }
        return -1;
    }

    static int classLock(int k) {
        int s = 0;
        synchronized (demo.SyncLoopReturn.class) {
            int i = 0;
            while (!(i >= k)) {
                if (i != 2) {
                    s = s + i;
                    i = i + 1;
                    continue;
                } else {
                    break;
                }
            }
        }
        return s;
    }

    int synchronizedInLoop(int limit) {
        int s = 0;
        for (int i = 0; !(i >= limit); i++) {
            Object t0 = this.lock;
            synchronized (t0) {
                s = s + i;
            }
        }
        return s;
    }

    int throwInLoop(int limit) {
        Object t0 = this.lock;
        synchronized (t0) {
            int i = 0;
            while (!(i >= limit)) {
                if (i != 2) {
                    i = i + 1;
                    continue;
                } else {
                    throw new IllegalStateException("boom");
                }
            }
        }
        return -1;
    }

    public static void main(String[] args) {
        SyncLoopReturn one = new SyncLoopReturn();
        java.io.PrintStream t0 = System.out;
        t0.println(one.breakExit(3));
        java.io.PrintStream t1 = System.out;
        t1.println(one.continueLoop(4));
        java.io.PrintStream t2 = System.out;
        t2.println(one.earlyReturn(3));
        System.out.println(one.n);
        java.io.PrintStream t3 = System.out;
        t3.println(one.returnAfterLoop(5));
        java.io.PrintStream t4 = System.out;
        t4.println(one.nestedLoops(4));
        java.io.PrintStream t5 = System.out;
        t5.println(one.paramLock(new Object(), 5));
        java.io.PrintStream t6 = System.out;
        t6.println(SyncLoopReturn.classLock(6));
        java.io.PrintStream t7 = System.out;
        t7.println(one.synchronizedInLoop(4));
        try {
            int t8 = one.throwInLoop(5);
        } catch (IllegalStateException e) {
            java.io.PrintStream t9 = System.out;
            t9.println(e.getMessage());
        }
        return;
    }
}
