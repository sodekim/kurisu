package demo;

public class LocalInLambda {
    int base = 10;

    public LocalInLambda() {
        super();
        return;
    }

    Runnable make(int q) {
        return () -> {
            java.io.PrintStream t0 = System.out;
            StringBuilder t1 = new StringBuilder().append("I");
            t0.println(t1.append(new demo.LocalInLambda$1InLambda(this, q).value()).toString());
            return;
        };
    }

    public static void main(String[] args) {
        new LocalInLambda().make(5).run();
        return;
    }
}
