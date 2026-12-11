package fixtures;

class AnonArg {
    static void take(Runnable r) {
        r.run();
    }

    static int run(final int k) {
        take(new Runnable() {
            public void run() {
                Trace.add(k * 2);
            }
        });
        return k;
    }
}
