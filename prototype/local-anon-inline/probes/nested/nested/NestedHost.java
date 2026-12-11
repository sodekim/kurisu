package nested;

class NestedHost {
    int f = 1;

    int run(final int a) {
        class L1 {
            int m() {
                class L2 {
                    int n() {
                        return a + f;
                    }
                }
                return new L2().n();
            }
        }
        return new L1().m();
    }
}
