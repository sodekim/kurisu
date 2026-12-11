package fixtures;

class AnonReturn {
    static Runnable make(final int k) {
        return new Runnable() {
            public void run() {
                Trace.add(k + 1);
            }
        };
    }
}
