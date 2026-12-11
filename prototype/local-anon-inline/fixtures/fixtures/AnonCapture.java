package fixtures;

class AnonCapture {
    int field = 7;
    static int sfield = 3;

    int run(final int a) {
        final int b = a * 2;
        Runnable r = new Runnable() {
            public void run() {
                Trace.add(field + b + sfield);
            }
        };
        r.run();
        return b + field;
    }
}
