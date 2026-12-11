package fixtures;

class LocalUnused {
    static int run() {
        class Never {
            int v() {
                return 11;
            }
        }
        Trace.add(11);
        return 11;
    }
}
