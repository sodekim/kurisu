package demo;

public class SelfContainedStaticInit {
    static final demo.SelfContainedStaticInit.Box HOLDER;

    static {
        HOLDER = new demo.SelfContainedStaticInit.Box() {
                @Override
                public int value() {
                    return 5 + new demo.SelfContainedStaticInit.Secret(null).secret();
                }
            };
    }

    public SelfContainedStaticInit() {
        super();
        return;
    }

    static interface Box {
        public abstract int value();
    }

    private static class Secret {
        private Secret() {
            super();
            return;
        }

        int secret() {
            return 2;
        }

        Secret(Object p0) {
            this();
            return;
        }
    }
}
