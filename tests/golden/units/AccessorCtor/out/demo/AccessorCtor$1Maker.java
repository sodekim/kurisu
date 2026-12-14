package demo;

class AccessorCtor$1Maker {
    final demo.AccessorCtor this$0;

    AccessorCtor$1Maker(demo.AccessorCtor this$0) {
        super();
        this.this$0 = this$0;
        return;
    }

    int value() {
        demo.AccessorCtor.Box box = new demo.AccessorCtor.Box(7, null);
        return box.read();
    }
}
