package demo;

public class LambdaCapture {
    private final int base;

    private int count;

    LambdaCapture(int base) {
        super();
        this.base = base;
        return;
    }

    int use(int n) {
        return this.base + n;
    }

    private int bump() {
        int t0 = this.count + 1;
        this.count = t0;
        return t0;
    }

    Runnable nonCapturing() {
        return () -> System.out.println(101);
    }

    Runnable thisCapturing() {
        return () -> {
            java.io.PrintStream t0 = System.out;
            t0.println(this.use(2));
            return;
        };
    }

    Runnable localCapturing(int start) {
        int limit = start + 2;
        return () -> System.out.println(start + limit);
    }

    Runnable serializable() {
        return (Runnable & java.io.Serializable) (() -> System.out.println(303));
    }

    Runnable nested(int n) {
        return () -> {
            Runnable inner = () -> System.out.println(n + 1);
            inner.run();
            return;
        };
    }

    Runnable boundRef() {
        return this::bump;
    }

    public static void main(String[] args) {
        LambdaCapture capture = new LambdaCapture(10);
        capture.nonCapturing().run();
        capture.thisCapturing().run();
        capture.localCapturing(3).run();
        capture.serializable().run();
        capture.nested(5).run();
        capture.boundRef().run();
        capture.boundRef().run();
        System.out.println(capture.count);
        return;
    }
}
