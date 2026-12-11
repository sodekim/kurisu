package fixtures;

class AnonCtorHost {
    int field = 5;
    int seen;

    AnonCtorHost(final int p) {
        Runnable r = new Runnable() {
            public void run() {
                Trace.add(field + p);
            }
        };
        r.run();
        seen = p;
    }

    int run() {
        return seen;
    }
}
