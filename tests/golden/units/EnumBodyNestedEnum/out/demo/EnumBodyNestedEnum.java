package demo;

public class EnumBodyNestedEnum {
    public EnumBodyNestedEnum() {
        super();
        return;
    }

    static int rank(demo.EnumBodyNestedEnum.Kind kind) {
        switch (kind) {
            case SMALL:
                return 1;
            case LARGE:
                return 2;
            default:
                return 0;
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(demo.EnumBodyNestedEnum.Kind.SMALL.size());
        java.io.PrintStream t1 = System.out;
        t1.println(demo.EnumBodyNestedEnum.Kind.LARGE.size());
        java.io.PrintStream t2 = System.out;
        t2.println(demo.EnumBodyNestedEnum.Kind.values().length);
        java.io.PrintStream t3 = System.out;
        int t4 = EnumBodyNestedEnum.rank(demo.EnumBodyNestedEnum.Kind.SMALL);
        t3.println(t4 + EnumBodyNestedEnum.rank(demo.EnumBodyNestedEnum.Kind.LARGE));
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
