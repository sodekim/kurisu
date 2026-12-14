package demo;

/**
 * ADR 0021 §9 `EnumBodyNotPromotable`, "a remaining statement reads the removed
 * machinery" shape: the user static initializer reads an enum static field
 * inside an `if` body. The T0 negative patches that `getstatic` to `$VALUES`,
 * so the kept statement depends on the machine code the promotion removes.
 */
public enum EnumBodyStaticIf {
    A {
        @Override
        int value() {
            return 1;
        }
    },
    B;

    static final int[] ARR = new int[] { 1, 2 };

    static int FLAG;

    static int COPY;

    static {
        if (FLAG == 0) {
            COPY = ARR.length;
        }
    }

    int value() {
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(COPY + A.value() + B.value());
    }
}
