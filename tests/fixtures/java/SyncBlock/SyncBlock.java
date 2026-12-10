package demo;

public class SyncBlock {
    private final Object lock = new Object();
    private final Object[] locks = {new Object(), new Object()};
    private int n;

    void empty() {
        synchronized (lock) {
        }
    }

    void fieldBlock() {
        synchronized (lock) {
            n++;
        }
    }

    void thisBlock() {
        synchronized (this) {
            n += 2;
        }
    }

    void paramBlock(Object o) {
        synchronized (o) {
            n += 3;
        }
    }

    void classBlock() {
        synchronized (SyncBlock.class) {
            n += 4;
        }
    }

    void localBlock() {
        Object local = lock;
        synchronized (local) {
            n += 5;
        }
    }

    int nested() {
        synchronized (lock) {
            synchronized (this) {
                n += 6;
            }
            try {
                synchronized (locks[0]) {
                    n += 7;
                }
            } catch (RuntimeException e) {
                n = -1;
            }
        }
        return n;
    }

    int tryOuter() {
        int result;
        try {
            synchronized (lock) {
                n += 8;
                result = n;
            }
        } finally {
            n += 1;
        }
        return result;
    }

    int expressionLock() {
        synchronized (lockFor()) {
            n += 9;
        }
        return n;
    }

    private Object lockFor() {
        return lock;
    }

    public static void main(String[] args) {
        SyncBlock one = new SyncBlock();
        one.empty();
        one.fieldBlock();
        one.thisBlock();
        one.paramBlock(one.lock);
        one.classBlock();
        one.localBlock();
        System.out.println(one.n);
        System.out.println(one.nested());
        System.out.println(one.tryOuter());
        System.out.println(one.n);
        System.out.println(one.expressionLock());
    }
}
