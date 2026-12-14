package demo;

public class AccessorCtor {
    public AccessorCtor() {
        super();
        return;
    }

    java.util.function.Supplier<java.lang.Integer> maker() {
        return () -> new demo.AccessorCtor$1Maker(this).value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("C");
        t0.println(t1.append(new AccessorCtor().maker().get()).toString());
        return;
    }

    static class Box {
        private final int value;

        private Box(int value) {
            super();
            this.value = value;
            return;
        }

        int read() {
            return this.value;
        }

        Box(int p0, Object p1) {
            this(p0);
            return;
        }
    }
}
