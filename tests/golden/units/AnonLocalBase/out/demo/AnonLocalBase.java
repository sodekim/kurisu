package demo;

public class AnonLocalBase {
    int base = 3;

    public AnonLocalBase() {
        super();
        return;
    }

    int run(int k) {
        demo.AnonLocalBase$1Base probe = (demo.AnonLocalBase$1Base) new demo.AnonLocalBase$1(this, k);
        return probe.seed();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("A");
        t0.println(t1.append(new AnonLocalBase().run(2)).toString());
        return;
    }
}
