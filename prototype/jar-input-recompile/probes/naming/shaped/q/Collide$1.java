package q;

final class Collide$1 implements Runnable {
    final Collide this$0;

    Collide$1(Collide outer) {
        this.this$0 = outer;
    }

    public void run() {
        System.out.println("field:" + (this.this$0.n + 1));
    }
}
