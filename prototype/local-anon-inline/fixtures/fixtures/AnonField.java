package fixtures;

class AnonField {
    int seed = 4;
    Runnable r = new Runnable() {
        public void run() {
            Trace.add(seed);
        }
    };

    int run() {
        r.run();
        return seed;
    }
}
