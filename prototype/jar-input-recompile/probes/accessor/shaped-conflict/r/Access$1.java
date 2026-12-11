package r;

final class Access$1 implements Runnable {
    final Access this$0;

    Access$1(Access outer) {
        this.this$0 = outer;
    }

    public void run() {
        System.out.println("field:" + (Access.access$000(this.this$0) + 1));
    }
}
