package fixtures;

class LocalInCtor {
    int f = 3;
    int seen;

    LocalInCtor(final int p) {
        class L {
            int v() {
                return f + p;
            }
        }
        seen = new L().v();
    }

    int run() {
        return seen;
    }
}
