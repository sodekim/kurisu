package demo;

public class MethodRefs extends java.util.ArrayList<java.lang.String> {
    private final String tag;

    MethodRefs() {
        this("t");
        return;
    }

    MethodRefs(String tag) {
        super();
        this.tag = tag;
        return;
    }

    static int twice(int n) {
        return n * 2;
    }

    int tagLength() {
        return this.tag.length();
    }

    private int secret() {
        return 7;
    }

    public int size() {
        return super.size() + 100;
    }

    static java.util.function.IntUnaryOperator staticRef() {
        return MethodRefs::twice;
    }

    static java.util.function.Function<java.lang.String, java.lang.Integer> unboundRef() {
        return String::length;
    }

    java.util.function.IntSupplier boundRef() {
        return this::tagLength;
    }

    static java.util.function.Function<java.lang.String, demo.MethodRefs> ctorRef() {
        return MethodRefs::new;
    }

    java.util.function.Supplier<java.lang.Integer> superRef() {
        return () -> super.size();
    }

    java.util.function.IntSupplier privateRef() {
        return this::secret;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(MethodRefs.staticRef().applyAsInt(4));
        java.io.PrintStream t1 = System.out;
        t1.println(MethodRefs.unboundRef().apply("abc"));
        MethodRefs refs = (MethodRefs) MethodRefs.ctorRef().apply("xyz");
        java.io.PrintStream t2 = System.out;
        t2.println(refs.boundRef().getAsInt());
        java.io.PrintStream t3 = System.out;
        t3.println(refs.superRef().get());
        java.io.PrintStream t4 = System.out;
        t4.println(refs.privateRef().getAsInt());
        java.io.PrintStream t5 = System.out;
        t5.println(refs.size());
        return;
    }
}
