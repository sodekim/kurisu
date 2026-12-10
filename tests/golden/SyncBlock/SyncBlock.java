package demo;

public class SyncBlock {
    private final Object lock = new Object();

    private final Object[] locks;

    private int n;

    public SyncBlock() {
        super();
        Object[] t0 = new Object[] { new Object(), new Object() };
        this.locks = t0;
        return;
    }

    void empty() {
        Object t0 = this.lock;
        synchronized (t0) {
        }
        return;
    }

    void fieldBlock() {
        Object t0 = this.lock;
        synchronized (t0) {
            this.n = this.n + 1;
        }
        return;
    }

    void thisBlock() {
        synchronized (this) {
            this.n = this.n + 2;
        }
        return;
    }

    void paramBlock(Object o) {
        synchronized (o) {
            this.n = this.n + 3;
        }
        return;
    }

    void classBlock() {
        synchronized (demo.SyncBlock.class) {
            this.n = this.n + 4;
        }
        return;
    }

    void localBlock() {
        Object local = this.lock;
        synchronized (local) {
            this.n = this.n + 5;
        }
        return;
    }

    int nested() {
        Object t4;
        Object t0 = this.lock;
        synchronized (t0) {
            synchronized (this) {
                this.n = this.n + 6;
            }
            try {
                Object t1 = this.locks[0];
                Object v2 = t1;
                synchronized (v2) {
                    this.n = this.n + 7;
                }
                Object t2 = v2;
                t4 = t2;
            } catch (RuntimeException e) {
                this.n = -1;
                RuntimeException t3 = e;
                t4 = t3;
            }
            Object v4 = t4;
        }
        return this.n;
    }

    int tryOuter() {
        try {
            Object t0 = this.lock;
            int result;
            synchronized (t0) {
                this.n = this.n + 8;
                result = this.n;
            }
            return result;
        } finally {
            this.n = this.n + 1;
        }
    }

    int expressionLock() {
        Object t0 = this.lockFor();
        synchronized (t0) {
            this.n = this.n + 9;
        }
        return this.n;
    }

    private Object lockFor() {
        return this.lock;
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
        java.io.PrintStream t0 = System.out;
        t0.println(one.nested());
        java.io.PrintStream t1 = System.out;
        t1.println(one.tryOuter());
        System.out.println(one.n);
        java.io.PrintStream t2 = System.out;
        t2.println(one.expressionLock());
        return;
    }
}
