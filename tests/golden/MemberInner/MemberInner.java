package demo;

class MemberInner {
    private static int calls;

    private int seed;

    class Inner extends demo.MemberInnerRunner {
        int total;

        Inner() {
            this(1);
            return;
        }

        Inner(int value) {
            super();
            MemberInner.this.seed = value;
            MemberInner.calls = MemberInner.calls + 1;
            this.total = MemberInner.this.seed + value;
            return;
        }

        int add(int k) {
            MemberInner.this.seed = MemberInner.this.seed + k;
            return MemberInner.this.seed + this.total;
        }

        int callCount() {
            return MemberInner.calls;
        }

        MemberInner outer() {
            return MemberInner.this;
        }
    }
}
