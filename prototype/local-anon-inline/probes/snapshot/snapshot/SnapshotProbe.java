package snapshot;

final class SnapshotProbe {
    static int calls;

    static int next() {
        calls++;
        return calls * 10;
    }

    static Runnable safe() {
        final int x = next();
        return new Runnable() {
            public void run() {
                System.out.println("value=" + x);
            }
        };
    }

    static Runnable unsafe() {
        return new Runnable() {
            public void run() {
                System.out.println("value=" + next());
            }
        };
    }

    public static void main(String[] args) {
        calls = 0;
        Runnable s = safe();
        s.run();
        s.run();
        System.out.println("safe-calls=" + calls);

        calls = 0;
        Runnable u = unsafe();
        u.run();
        u.run();
        System.out.println("unsafe-calls=" + calls);
    }
}
