package p;

import java.util.function.Supplier;

// Hand-written stand-in for kurisu's target output (ADR 0015).
// Method order is deliberately reversed relative to the input class, which is
// what a decompiler may do; local-class binary names are expected to shift.
public class Outer {
    private int secret = 7;

    public class Inner {
        public int value() {
            return secret + 1;
        }
    }

    public static class Nested {
        public int value() {
            return 10;
        }
    }

    public Object localInstance(int a) {
        class Local {
            int value() {
                return a * 2;
            }
        }
        return new Local();
    }

    public int local(int a) {
        class Local {
            int value() {
                return a + secret;
            }
        }
        return new Local().value();
    }

    public Supplier<Integer> anon() {
        return new Supplier<Integer>() {
            public Integer get() {
                return secret + 3;
            }
        };
    }
}
