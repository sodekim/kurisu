package r;

// Same as shaped-conflict, but the retained accessor is renamed out of javac's
// access$NNN namespace. Synthetic accessor names are implementation details,
// so renaming them does not change the source-level class identity.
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

    static int kurisu$access$0(Access a) {
        return a.n;
    }
}
