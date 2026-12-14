package demo;

import ext.ExtBase;
import java.util.function.Supplier;

/**
 * P12's host: a top-level class extending an external class, with a member
 * class, a local class, an anonymous class and a lambda body hosting a local
 * class. The last one cannot be inlined in v0.2 (ADR 0020 §4: 档 4), so it is
 * written as a standalone same-package class named after its binary name — the
 * file that makes the recompile gate's post-assertions meaningful.
 */
public class TreeTop extends ExtBase {
    private int weight = 4;

    static class Cache {
        int hits() {
            return 3;
        }
    }

    String run(final int seed) {
        class Local {
            int plus(int x) {
                return x + seed;
            }
        }
        Runnable anon = new Runnable() {
            public void run() {
                weight = weight + seed;
            }
        };
        anon.run();
        return tag() + ":" + new Local().plus(new Cache().hits()) + ":" + weight;
    }

    Supplier<String> deferred(final int q) {
        return () -> {
            class InLambda {
                String value() {
                    return q + "/" + weight;
                }
            }
            return new InLambda().value();
        };
    }
}
