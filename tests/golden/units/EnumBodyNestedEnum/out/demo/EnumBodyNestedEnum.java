package demo;

public class EnumBodyNestedEnum {
    public EnumBodyNestedEnum() {
        super();
        return;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(demo.EnumBodyNestedEnum.Kind.SMALL.size());
        java.io.PrintStream t1 = System.out;
        t1.println(demo.EnumBodyNestedEnum.Kind.LARGE.size());
        java.io.PrintStream t2 = System.out;
        t2.println(demo.EnumBodyNestedEnum.Kind.values().length);
        return;
    }

    static enum Kind {
        SMALL {
            int size() {
                return 1;
            }
        },
        LARGE {
            int size() {
                return 100;
            }
        };

        private Kind() {
            return;
        }

        int size() {
            return 0;
        }
    }
}
