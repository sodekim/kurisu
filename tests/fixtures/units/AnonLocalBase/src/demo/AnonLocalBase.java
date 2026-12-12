package demo;

/**
 * B6: the anonymous class extends a local class that captures the host
 * instance and an effective-final parameter. A local base is written as its
 * own same-package top-level class, so the anonymous class cannot name it as
 * `new Base(...) { ... }` any more: the whole chain is promoted together.
 */
public class AnonLocalBase {
    int base = 3;

    int run(final int k) {
        class Base {
            int seed() {
                return k + base;
            }
        }
        Base probe = new Base() {
            @Override
            int seed() {
                return super.seed() + 1;
            }
        };
        return probe.seed();
    }

    public static void main(String[] args) {
        System.out.println("A" + new AnonLocalBase().run(2));
    }
}
