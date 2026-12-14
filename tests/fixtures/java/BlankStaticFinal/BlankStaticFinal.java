package demo;

/**
 * P25 (ADR 0029 §2): a blank `static final` is written by a `putstatic` in
 * `<clinit>`, wherever that store sits. The write test is an address test on
 * the classfile, so a store inside a `try`, a loop or after a conditional
 * throw still keeps the declaration blank and leaves the assignment in
 * `static {}`. Writing `= 0` at the declaration makes javac 8 reject the
 * generated source (`cannot assign a value to final variable`).
 */
public class BlankStaticFinal {
    static final int DIRECT;

    static final int VIA_IF;

    static final int VIA_TRY;

    static final int VIA_LOOP;

    static final int VIA_AFTER_THROW;

    static final long WIDE;

    static final String TEXT;

    static final boolean FLAG;

    static {
        DIRECT = 1;
        if (probe() > 0) {
            VIA_IF = 2;
        } else {
            VIA_IF = 3;
        }
        try {
            VIA_TRY = compute(4);
        } finally {
            touch();
        }
        int i = 0;
        while (true) {
            if (i > 2) {
                VIA_LOOP = 5 + i;
                break;
            }
            i++;
        }
        VIA_AFTER_THROW = 6;
        if (VIA_AFTER_THROW < 0) {
            throw new IllegalStateException("unreachable");
        }
        WIDE = 7L;
        TEXT = "t" + DIRECT;
        FLAG = TEXT.length() == 2;
    }

    static int probe() {
        return 1;
    }

    static int compute(int value) {
        return value * 2;
    }

    static void touch() {
    }

    public static void main(String[] args) {
        System.out.println(DIRECT);
        System.out.println(VIA_IF);
        System.out.println(VIA_TRY);
        System.out.println(VIA_LOOP);
        System.out.println(VIA_AFTER_THROW);
        System.out.println(WIDE);
        System.out.println(TEXT);
        System.out.println(FLAG);
    }
}
