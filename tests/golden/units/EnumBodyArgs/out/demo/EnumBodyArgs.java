package demo;

public enum EnumBodyArgs {
    A(EnumBodyArgs.seed()),
    B(EnumBodyArgs.seed() + 1) {
        String tag() {
            return new StringBuilder().append("b:").append(this.code).toString();
        }
    },
    C {
        String tag() {
            return new StringBuilder().append("c:").append(this.code).toString();
        }
    };

    static final int BASE = 10;

    final int code;

    private EnumBodyArgs() {
        this(10);
        return;
    }

    private EnumBodyArgs(int code) {
        this.code = code;
        return;
    }

    String tag() {
        return new StringBuilder().append("x:").append(this.code).toString();
    }

    static int seed() {
        return 7;
    }

    public static void main(String[] args) {
        System.out.println(EnumBodyArgs.A.code);
        System.out.println(EnumBodyArgs.B.code);
        System.out.println(EnumBodyArgs.C.code);
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyArgs.A.tag());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyArgs.B.tag());
        java.io.PrintStream t2 = System.out;
        t2.println(EnumBodyArgs.C.tag());
        return;
    }
}
