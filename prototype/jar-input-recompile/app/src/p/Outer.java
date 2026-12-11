package p;

import java.util.function.Supplier;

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

    public int local(int a) {
        class Local {
            int value() {
                return a + secret;
            }
        }
        return new Local().value();
    }

    public Object localInstance(int a) {
        class Local {
            int value() {
                return a * 2;
            }
        }
        return new Local();
    }

    public Supplier<Integer> anon() {
        return new Supplier<Integer>() {
            public Integer get() {
                return secret + 3;
            }
        };
    }
}
