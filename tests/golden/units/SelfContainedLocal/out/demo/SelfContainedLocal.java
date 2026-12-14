package demo;

public class SelfContainedLocal {
    int base = 10;

    public SelfContainedLocal() {
        super();
        return;
    }

    static int privateBase() {
        class Local extends demo.SelfContainedLocal.Secret {
            Local() {
                super();
                return;
            }

            int value() {
                return this.secret() + 1;
            }
        }
        Local local = new Local();
        return local.value();
    }

    int renameShadow(int x) {
        class Local {
            Local() {
                super();
                return;
            }

            int add(int x_2) {
                return x_2 + 1;
            }

            int use() {
                return x + SelfContainedLocal.this.base;
            }
        }
        Local first = new Local();
        Local second = new Local();
        int t0 = first.use();
        return t0 + second.add(3);
    }

    int fieldShadow(int this$0) {
        class Local {
            final int val$this$0;

            final SelfContainedLocal this$0;

            Local(SelfContainedLocal this$0, int p1) {
                super();
                this.this$0 = this$0;
                this.val$this$0 = p1;
                return;
            }

            int value() {
                return this.val$this$0 + this.this$0.base;
            }
        }
        Local first = new Local(this, this$0);
        Local second = new Local(this, this$0);
        int t0 = first.value();
        return t0 + second.value();
    }

    private static class Secret {
        Secret() {
            super();
            return;
        }

        int secret() {
            return 4;
        }
    }
}
