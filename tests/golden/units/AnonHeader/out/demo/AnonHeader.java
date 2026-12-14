package demo;

public class AnonHeader {
    public AnonHeader() {
        super();
        return;
    }

    static int run(int k) {
        int sum = 0;
        for (int i = new demo.AnonHeader.Base() {
        @Override
        public int value() {
            return k;
        }
    }.value(); !(i >= 12); i++) {
            sum += i;
        }
        return sum;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(AnonHeader.run(3));
        return;
    }

    static interface Base {
        public abstract int value();
    }
}
