package demo;

public class AccessorKept {
    private int secret = 41;

    private String label = "s";

    public AccessorKept() {
        super();
        return;
    }

    java.util.function.Supplier<java.lang.Integer> reader() {
        return () -> new demo.AccessorKept$1Reader(this).read();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("K");
        t0.println(t1.append(new AccessorKept().reader().get()).toString());
        return;
    }

    static int $access$000(AccessorKept p0) {
        return p0.secret;
    }

    static String $access$100(AccessorKept p0) {
        return p0.label;
    }
}
