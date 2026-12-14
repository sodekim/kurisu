package demo;

public class LambdaPromote {
    public LambdaPromote() {
        super();
        return;
    }

    demo.LambdaPromote.Fn make(int seed) {
        return () -> new demo.LambdaPromote$1Sub(this, seed).value();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("P");
        t0.println(t1.append(new LambdaPromote().make(21).run()).toString());
        return;
    }

    static interface Fn {
        public abstract int run();
    }
}
