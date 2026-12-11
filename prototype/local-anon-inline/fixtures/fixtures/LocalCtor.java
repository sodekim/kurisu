package fixtures;

class LocalCtor {
    static int run(final int a) {
        class L {
            final int v;

            L(int v) {
                this.v = v;
            }

            int calc() {
                return v + a;
            }
        }
        return new L(3).calc();
    }
}
