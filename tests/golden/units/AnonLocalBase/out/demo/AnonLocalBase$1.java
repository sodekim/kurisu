package demo;

class AnonLocalBase$1 extends demo.AnonLocalBase$1Base {
    final int val$k;

    final demo.AnonLocalBase this$0;

    AnonLocalBase$1(demo.AnonLocalBase this$0, int p1) {
        super(this$0, p1);
        this.this$0 = this$0;
        this.val$k = p1;
        return;
    }

    @Override
    int seed() {
        return super.seed() + 1;
    }
}
