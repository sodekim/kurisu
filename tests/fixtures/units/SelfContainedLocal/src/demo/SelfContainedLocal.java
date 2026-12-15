package demo;

/**
 * P33 (ADR 0035 §1/§2): an independent fallback cannot print a host `private`
 * nested type, so a local class extending one must inline. The same fixture
 * pins both capture-masking outcomes: a variable clash is renamed, while a
 * field clash keeps the synthetic capture members.
 */
public class SelfContainedLocal {
    private static class Secret {
        Secret() {
        }

        int secret() {
            return 4;
        }
    }

    int base = 10;

    static int privateBase() {
        class Local extends Secret {
            int value() {
                return secret() + 1;
            }
        }
        Local local = new Local();
        return local.value();
    }

    int renameShadow(final int x) {
        class Local {
            int add(int x) {
                return x + 1;
            }

            int use() {
                return x + base;
            }
        }
        Local first = new Local();
        Local second = new Local();
        return first.use() + second.add(3);
    }

    int fieldShadow(final int this$0) {
        class Local {
            int value() {
                return this$0 + base;
            }
        }
        Local first = new Local();
        Local second = new Local();
        return first.value() + second.value();
    }
}
