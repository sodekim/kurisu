package thisdeleg;

class LocalDeleg {
    static int run(final int a) {
        class L {
            final int v;

            L() {
                this(a + 1);
            }

            L(int v) {
                this.v = v;
            }
        }
        return new L().v;
    }
}
