package fixtures;

class LocalRunnable {
    static int run(final int a) {
        class L implements Runnable {
            public void run() {
                Trace.add(a);
            }
        }
        new L().run();
        return a;
    }
}
