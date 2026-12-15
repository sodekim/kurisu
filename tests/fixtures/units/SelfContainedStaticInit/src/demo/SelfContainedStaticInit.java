package demo;

/**
 * P35 (ADR 0035 §3): `<clinit>` / `static {}` is a statement slot too. The
 * anonymous class created there extends a host `private` nested type, so it
 * cannot be written standalone; it must inline into the static block.
 */
public class SelfContainedStaticInit {
    private static class Secret {
        int secret() {
            return 2;
        }
    }

    interface Box {
        int value();
    }

    static final Box HOLDER;

    static {
        final int seed = 5;
        HOLDER = new Box() {
            public int value() {
                return seed + new Secret().secret();
            }
        };
    }
}
