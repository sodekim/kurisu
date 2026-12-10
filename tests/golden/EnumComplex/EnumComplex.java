package demo;

final class EnumComplex {
    public static final EnumComplex ALPHA;

    public static final EnumComplex BETA;

    final int value;

    static int touched;

    private static final EnumComplex[] $VALUES;

    static {
        ALPHA = new EnumComplex("ALPHA", 0, 1);
        BETA = new EnumComplex("BETA", 1, 2);
        EnumComplex[] t0 = new EnumComplex[2];
        t0[0] = EnumComplex.ALPHA;
        t0[1] = EnumComplex.BETA;
        $VALUES = t0;
    }

    private EnumComplex(String p0, int p1, int value) {
        super();
        this.value = value;
        EnumComplex.bump();
        return;
    }

    static void bump() {
        EnumComplex.touched = EnumComplex.touched + 1;
        return;
    }

    int doubled() {
        return this.value * 2;
    }

    public static void main(String[] args) {
        System.out.println(EnumComplex.ALPHA.value);
        System.out.println(EnumComplex.BETA.value);
        System.out.println(EnumComplex.touched);
        java.io.PrintStream t0 = System.out;
        t0.println(EnumComplex.ALPHA.doubled());
        return;
    }
}
