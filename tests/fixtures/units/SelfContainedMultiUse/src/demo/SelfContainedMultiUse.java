package demo;

/**
 * N23 (ADR 0035 §2): an instance field initializer with an anonymous class is
 * copied into every constructor, so the same anonymous class has multiple use
 * points. It extends a host `private` nested type: no inline shape and no
 * self-contained standalone form, so it fails `StandaloneIllegal`.
 */
public class SelfContainedMultiUse {
    interface Box {
        int value();
    }

    private static class Secret implements Box {
        Secret() {
        }

        public int value() {
            return 2;
        }

        int secret() {
            return 1;
        }
    }

    final Box box = new Secret() {
        public int value() {
            return secret() + 1;
        }
    };

    SelfContainedMultiUse() {
    }

    SelfContainedMultiUse(int ignored) {
    }

    int value() {
        return box.value();
    }
}
