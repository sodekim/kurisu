package fixtures;

final class Trace {
    static int hash;
    static int calls;

    static void add(int v) {
        hash = hash * 31 + v;
    }

    static int next() {
        calls++;
        return calls * 7;
    }

    static void reset() {
        hash = 0;
        calls = 0;
    }
}
