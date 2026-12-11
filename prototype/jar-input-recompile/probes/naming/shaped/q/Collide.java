package q;

// ADR 0015 fallback: field-initializer anonymous class becomes $1 and is kept
// out of the host source. The method anonymous class is inlined as source.
public class Collide {
    int n = 1;

    public final Runnable field = new Collide$1(this);

    public Runnable method() {
        return new Runnable() {
            public void run() {
                System.out.println("method:" + (Collide.this.n + 2));
            }
        };
    }
}
