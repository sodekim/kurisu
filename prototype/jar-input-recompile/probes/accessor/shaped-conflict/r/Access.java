package r;

// ADR 0015 §7 taken literally: the fallback calls the retained accessor and
// the host declares it. The inlined method anonymous class reads the private
// field, so javac wants to synthesize access$000 itself.
public class Access {
    private int n = 1;

    public final Runnable field = new Access$1(this);

    public Runnable method() {
        return new Runnable() {
            public void run() {
                System.out.println("method:" + (Access.this.n + 2));
            }
        };
    }

    static int access$000(Access a) {
        return a.n;
    }
}
