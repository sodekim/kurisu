package demo;

public class CaptureUnused {
    int base = 2;

    public CaptureUnused() {
        super();
        return;
    }

    int multi(int a) {
        demo.CaptureUnused$1Multi t0 = new demo.CaptureUnused$1Multi(this, a);
        demo.CaptureUnused$1Multi t1 = new demo.CaptureUnused$1Multi(this, 3, a);
        return 0;
    }

    void unused(int q) {
        return;
    }

    public static void main(String[] args) {
        CaptureUnused unit = new CaptureUnused();
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("R");
        t0.println(t1.append(unit.multi(2)).toString());
        unit.unused(1);
        return;
    }
}
