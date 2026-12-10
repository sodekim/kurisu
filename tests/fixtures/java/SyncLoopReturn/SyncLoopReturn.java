package demo;

public class SyncLoopReturn {
    private final Object lock = new Object();
    private int n;

    int breakExit(int limit) {
        int s = 0;
        synchronized (lock) {
            for (int i = 0; i < 10; i++) {
                if (i == limit) {
                    break;
                }
                s += i;
            }
        }
        return s;
    }

    int continueLoop(int skip) {
        int s = 0;
        synchronized (lock) {
            for (int i = 0; i < 10; i++) {
                if (i == skip) {
                    continue;
                }
                s += i;
            }
        }
        return s;
    }

    int earlyReturn(int limit) {
        synchronized (lock) {
            for (int i = 0; i < 10; i++) {
                if (i == limit) {
                    return n + i;
                }
                n++;
            }
            return -1;
        }
    }

    int returnAfterLoop(int limit) {
        int s = 0;
        synchronized (lock) {
            for (int i = 0; i < limit; i++) {
                s += i;
            }
            return s;
        }
    }

    int nestedLoops(int columns) {
        int s = 0;
        synchronized (this) {
            for (int i = 0; i < 5; i++) {
                for (int j = 0; j < columns; j++) {
                    if (j == 2) {
                        break;
                    }
                    s += i + j;
                }
                if (i == 3) {
                    break;
                }
            }
        }
        return s;
    }

    int paramLock(Object o, int limit) {
        synchronized (o) {
            for (int i = 0; i < limit; i++) {
                if (i == 2) {
                    return i;
                }
            }
            return -1;
        }
    }

    static int classLock(int k) {
        int s = 0;
        synchronized (SyncLoopReturn.class) {
            for (int i = 0; i < k; i++) {
                if (i == 2) {
                    break;
                }
                s += i;
            }
        }
        return s;
    }

    int synchronizedInLoop(int limit) {
        int s = 0;
        for (int i = 0; i < limit; i++) {
            synchronized (lock) {
                s += i;
            }
        }
        return s;
    }

    int throwInLoop(int limit) {
        synchronized (lock) {
            for (int i = 0; i < limit; i++) {
                if (i == 2) {
                    throw new IllegalStateException("boom");
                }
            }
            return -1;
        }
    }

    public static void main(String[] args) {
        SyncLoopReturn one = new SyncLoopReturn();
        System.out.println(one.breakExit(3));
        System.out.println(one.continueLoop(4));
        System.out.println(one.earlyReturn(3));
        System.out.println(one.n);
        System.out.println(one.returnAfterLoop(5));
        System.out.println(one.nestedLoops(4));
        System.out.println(one.paramLock(new Object(), 5));
        System.out.println(SyncLoopReturn.classLock(6));
        System.out.println(one.synchronizedInLoop(4));
        try {
            one.throwInLoop(5);
        } catch (IllegalStateException e) {
            System.out.println(e.getMessage());
        }
    }
}
