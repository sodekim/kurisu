package fixtures;

class LocalUnusedCapture {
    static int run() {
        int a = 5;
        class Never {
            int v() {
                return a;
            }
        }
        Trace.add(a);
        return a;
    }
}
