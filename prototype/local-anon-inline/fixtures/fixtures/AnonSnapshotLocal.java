package fixtures;

class AnonSnapshotLocal {
    static int run() {
        final int x = Trace.next();
        Runnable r = new Runnable() {
            public void run() {
                Trace.add(x);
            }
        };
        r.run();
        return x;
    }
}
