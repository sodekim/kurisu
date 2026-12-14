package demo;

class AnonLocalBase$1Base {
    final int val$k;

    final demo.AnonLocalBase this$0;

    AnonLocalBase$1Base(demo.AnonLocalBase this$0, int p1) {
        super();
        this.this$0 = this$0;
        this.val$k = p1;
        return;
    }

    int seed() {
        return this.val$k + this.this$0.base;
    }
}
