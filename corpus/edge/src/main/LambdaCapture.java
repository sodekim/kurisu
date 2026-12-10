package edge;

import java.util.function.IntSupplier;
import java.util.function.Supplier;

public class LambdaCapture {
    private final int base = 7;

    public Supplier<String> nonCapturing() {
        return () -> "plain";
    }

    public IntSupplier thisCapture() {
        return () -> base + 1;
    }

    public IntSupplier localCapture(int seed) {
        int local = seed * 2;
        return () -> local + base;
    }

    public Supplier<Supplier<String>> nested(int n) {
        return () -> () -> "n=" + n;
    }
}
