package demo;

import java.io.Serializable;

public class LambdaCapture {
    private final int base;
    private int count;

    LambdaCapture(int base) {
        this.base = base;
    }

    int use(int n) {
        return base + n;
    }

    private int bump() {
        return ++count;
    }

    Runnable nonCapturing() {
        return () -> System.out.println(101);
    }

    Runnable thisCapturing() {
        return () -> System.out.println(this.use(2));
    }

    Runnable localCapturing(int start) {
        int limit = start + 2;
        return () -> System.out.println(start + limit);
    }

    Runnable serializable() {
        return (Runnable & Serializable) () -> System.out.println(303);
    }

    Runnable nested(int n) {
        return () -> {
            Runnable inner = () -> System.out.println(n + 1);
            inner.run();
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
    }
}
