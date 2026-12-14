package demo;

public enum EnumBodyAbstract {
    ADD {
        int apply(int left, int right) {
            return left + right;
        }

        String label() {
            return "plus";
        }
    },
    MUL {
        int apply(int left, int right) {
            return left * right;
        }
    };

    private EnumBodyAbstract() {
        return;
    }

    abstract int apply(int p0, int p1);

    String label() {
        return "plain";
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyAbstract.ADD.apply(2, 3));
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyAbstract.MUL.apply(2, 3));
        java.io.PrintStream t2 = System.out;
        t2.println(EnumBodyAbstract.ADD.label());
        java.io.PrintStream t3 = System.out;
        t3.println(EnumBodyAbstract.MUL.label());
        java.io.PrintStream t4 = System.out;
        t4.println(EnumBodyAbstract.ADD.ordinal());
        java.io.PrintStream t5 = System.out;
        t5.println(EnumBodyAbstract.MUL.name());
        return;
    }
}
