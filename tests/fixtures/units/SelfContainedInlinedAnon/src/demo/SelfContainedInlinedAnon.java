package demo;

/**
 * P34 (ADR 0035 §3): the only use point of the local class sits inside an
 * anonymous class that is itself inlined (the `ReduceOps` shape). The use-point
 * walk must descend `NewAnon.class`, and the declaration lands before the
 * statement that holds the inlined anonymous expression.
 */
public class SelfContainedInlinedAnon {
    int base = 10;

    private static class Secret {
        Secret() {
        }

        int secret() {
            return 3;
        }
    }

    interface Sink {
        int size();
    }

    interface Factory {
        Sink make();
    }

    int anonFieldShadow(final int this$0) {
        Sink sink = new Sink() {
            public int size() {
                return this$0 + base;
            }
        };
        return sink.size();
    }

    static Factory factory() {
        class Local extends Secret implements Sink {
            public int size() {
                return secret() + 1;
            }
        }
        return new Factory() {
            public Sink make() {
                return new Local();
            }
        };
    }
}
