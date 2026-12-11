public class Branchy {
    public Branchy() {
        super();
        return;
    }

    static int sign(int x) {
        if (x <= 0) {
            return -1;
        } else {
            return 1;
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(Branchy.sign(3));
        return;
    }
}
