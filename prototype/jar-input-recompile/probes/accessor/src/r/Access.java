package r;

// Input side of the accessor probe: a private field is read by both a
// field-initializer anonymous class ($1, fallback) and a method anonymous
// class ($2, inlined). javac 8 synthesizes access$000(Access) for the field.
public class Access {
    private int n = 1;

    public final Runnable field = new Runnable() {
        public void run() {
            System.out.println("field:" + (n + 1));
        }
    };

    public Runnable method() {
        return new Runnable() {
            public void run() {
                System.out.println("method:" + (n + 2));
            }
        };
    }
}
