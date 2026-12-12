package demo;

/**
 * B4: a local class extending another local class inside a lambda body. Both
 * are promoted to same-package top-level classes (ADR 0015 §7), so the
 * `extends` chain stays legal and nothing is `StandaloneIllegal`.
 */
public class LambdaPromote {
    interface Fn {
        int run();
    }

    Fn make(final int seed) {
        return () -> {
            class Base {
                int value() {
                    return seed;
                }
            }
            class Sub extends Base {
                @Override
                int value() {
                    return super.value() * 2;
                }
            }
            return new Sub().value();
        };
    }

    public static void main(String[] args) {
        System.out.println("P" + new LambdaPromote().make(21).run());
    }
}
