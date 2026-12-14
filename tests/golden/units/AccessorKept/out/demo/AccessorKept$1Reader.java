package demo;

class AccessorKept$1Reader {
    final demo.AccessorKept this$0;

    AccessorKept$1Reader(demo.AccessorKept this$0) {
        super();
        this.this$0 = this$0;
        return;
    }

    int read() {
        int t0 = demo.AccessorKept.$access$000(this.this$0);
        return t0 + demo.AccessorKept.$access$100(this.this$0).length();
    }
}
