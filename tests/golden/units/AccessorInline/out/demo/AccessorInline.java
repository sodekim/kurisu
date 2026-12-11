package demo;

public class AccessorInline {
    private int count = 1;

    private String label = "a";

    private static String tag;

    private static int total;

    static {
        AccessorInline.tag = "t";
        AccessorInline.total = 0;
    }

    public AccessorInline() {
        super();
        return;
    }

    private int bump() {
        this.count = this.count + 1;
        return this.count;
    }

    private static int addStatic(int x) {
        AccessorInline.total += x;
        return AccessorInline.total;
    }

    int run() {
        demo.AccessorInline.Inner inner = new demo.AccessorInline.Inner();
        inner.write(5);
        inner.increment();
        inner.retag("b");
        demo.AccessorInline.Staff staff = new demo.AccessorInline.Staff();
        staff.writeStatic(3);
        int t0 = inner.read();
        int t1 = t0 + staff.readStatic();
        int t2 = t1 + inner.callBump();
        int result = t2 + staff.callStatic(2);
        int t3 = result + inner.tag().length();
        result = t3 + this.label.length();
        return result;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("I");
        t0.println(t1.append(new AccessorInline().run()).toString());
        return;
    }

    class Inner {
        Inner() {
            super();
            return;
        }

        int read() {
            return AccessorInline.this.count;
        }

        void write(int value) {
            AccessorInline.this.count = value;
            return;
        }

        void increment() {
            AccessorInline t0 = AccessorInline.this;
            t0.count = AccessorInline.this.count + 1;
            return;
        }

        String tag() {
            return AccessorInline.tag;
        }

        void retag(String value) {
            AccessorInline.tag = value;
            return;
        }

        int callBump() {
            return AccessorInline.this.bump();
        }
    }

    static class Staff {
        Staff() {
            super();
            return;
        }

        int readStatic() {
            return AccessorInline.total;
        }

        void writeStatic(int value) {
            AccessorInline.total = value;
            return;
        }

        int callStatic(int x) {
            return AccessorInline.addStatic(x);
        }
    }
}
