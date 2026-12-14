package demo;

public class SelfContainedInlinedAnon {
    int base = 10;

    public SelfContainedInlinedAnon() {
        super();
        return;
    }

    int anonFieldShadow(int this$0) {
        int cap$32768 = this$0;
        demo.SelfContainedInlinedAnon.Sink sink = new demo.SelfContainedInlinedAnon.Sink() {
                @Override
                public int size() {
                    return cap$32768 + SelfContainedInlinedAnon.this.base;
                }
            };
        return sink.size();
    }

    static demo.SelfContainedInlinedAnon.Factory factory() {
        class Local extends demo.SelfContainedInlinedAnon.Secret implements demo.SelfContainedInlinedAnon.Sink {
            Local() {
                super();
                return;
            }

            @Override
            public int size() {
                return this.secret() + 1;
            }
        }
        return new demo.SelfContainedInlinedAnon.Factory() {
                @Override
                public demo.SelfContainedInlinedAnon.Sink make() {
                    return new Local();
                }
            };
    }

    static interface Factory {
        public abstract demo.SelfContainedInlinedAnon.Sink make();
    }

    private static class Secret {
        Secret() {
            super();
            return;
        }

        int secret() {
            return 3;
        }
    }

    static interface Sink {
        public abstract int size();
    }
}
