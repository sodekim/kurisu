package p;

import java.util.function.Supplier;

// ADR 0015 §7: the field-initializer anonymous class has no statement position
// for a capture snapshot, so it becomes a package-private top-level fallback
// class that keeps the original binary name. The host keeps the access$ method
// the fallback calls.
public class HostFieldAnon {
    private int flag = 5;

    public final Supplier<Integer> hook = new HostFieldAnon$1(this);

    static int access$000(HostFieldAnon h) {
        return h.flag;
    }
}
