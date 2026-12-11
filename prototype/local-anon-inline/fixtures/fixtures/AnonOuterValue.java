package fixtures;

class AnonOuterValue {
    static int id(Object o) {
        return 7;
    }

    int run() {
        Runnable r = new Runnable() {
            public void run() {
                Trace.add(id(AnonOuterValue.this));
            }
        };
        r.run();
        return 7;
    }
}
