package demo;

/**
 * N22 (ADR 0035 §2): the host method holding the anonymous class becomes a
 * placeholder (`--struct-limit=0` turns its try/catch into
 * `StructDispatchUnsound`), so the anonymous class has no inline slot. It
 * depends on a host `private` nested type and fails `StandaloneIllegal`; the
 * host class itself is still written with its placeholder.
 */
public class SelfContainedHostPlaceholder {
    private static class Secret {
        Secret() {
        }

        int secret() {
            return 1;
        }
    }

    interface Box {
        int value();
    }

    int broken(int x) {
        try {
            Box box = new Box() {
                public int value() {
                    return new Secret().secret();
                }
            };
            if (x > 0) {
                return box.value();
            }
            return 0;
        } catch (RuntimeException error) {
            return -1;
        }
    }

    int healthy() {
        return 3;
    }

    public static void main(String[] args) {
        System.out.println("H" + new SelfContainedHostPlaceholder().healthy());
    }
}
