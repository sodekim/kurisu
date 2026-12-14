package demo;

public enum EnumBodyArgs {
    A(seed()),
    B(seed() + 1) {
        @Override
        String tag() {
            return "b:" + code;
        }
    },
    C {
        @Override
        String tag() {
            return "c:" + code;
        }
    };

    static final int BASE = 10;
    final int code;

    EnumBodyArgs() {
        this(BASE);
    }

    EnumBodyArgs(int code) {
        this.code = code;
    }

    String tag() {
        return "x:" + code;
    }

    static int seed() {
        return 7;
    }

    public static void main(String[] args) {
        System.out.println(A.code);
        System.out.println(B.code);
        System.out.println(C.code);
        System.out.println(A.tag());
        System.out.println(B.tag());
        System.out.println(C.tag());
    }
}
