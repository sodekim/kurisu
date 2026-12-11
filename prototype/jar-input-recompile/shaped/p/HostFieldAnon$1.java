package p;

// ADR 0015 §7 fallback shape: original binary name as a top-level class,
// package-private, synthetic capture field kept, accessor call kept.
final class HostFieldAnon$1 implements java.util.function.Supplier<Integer> {
    final HostFieldAnon this$0;

    HostFieldAnon$1(HostFieldAnon outer) {
        this.this$0 = outer;
    }

    public Integer get() {
        return HostFieldAnon.access$000(this.this$0) + 1;
    }
}
