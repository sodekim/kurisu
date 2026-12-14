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
        class Unused {
            final int val$q;

            final CaptureUnused this$0;

            Unused(CaptureUnused this$0, int p1) {
                super();
                this.this$0 = this$0;
                this.val$q = p1;
                return;
            }

            int value() {
                return this.val$q + this.this$0.base;
            }
        }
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
