package p;

import java.util.function.Supplier;

public class HostFieldAnon {
    private int flag = 5;

    public final Supplier<Integer> hook = new Supplier<Integer>() {
        public Integer get() {
            return flag + 1;
        }
    };
}
