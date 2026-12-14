package demo;

class LambdaPromote$1Sub extends demo.LambdaPromote$1Base {
    final int val$seed;

    final demo.LambdaPromote this$0;

    LambdaPromote$1Sub(demo.LambdaPromote this$0, int p1) {
        super(this$0, p1);
        this.this$0 = this$0;
        this.val$seed = p1;
        return;
    }

    @Override
    int value() {
        return super.value() * 2;
    }
}
