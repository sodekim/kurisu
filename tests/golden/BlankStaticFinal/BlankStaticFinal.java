package demo;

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
        boolean t0;
        DIRECT = 1;
        if (BlankStaticFinal.probe() <= 0) {
            VIA_IF = 3;
        } else {
            VIA_IF = 2;
        }
        try {
            VIA_TRY = BlankStaticFinal.compute(4);
        } finally {
            BlankStaticFinal.touch();
        }
        int i = 0;
        while (i <= 2) {
            i++;
        }
        VIA_LOOP = 5 + i;
        VIA_AFTER_THROW = 6;
        if (BlankStaticFinal.VIA_AFTER_THROW >= 0) {
            WIDE = 7L;
            TEXT = new StringBuilder().append("t").append(BlankStaticFinal.DIRECT).toString();
            t0 = BlankStaticFinal.TEXT.length() == 2;
            FLAG = t0;
        } else {
            throw new IllegalStateException("unreachable");
        }
    }

    public BlankStaticFinal() {
        super();
        return;
    }

    static int probe() {
        return 1;
    }

    static int compute(int value) {
        return value * 2;
    }

    static void touch() {
        return;
    }

    public static void main(String[] args) {
        System.out.println(BlankStaticFinal.DIRECT);
        System.out.println(BlankStaticFinal.VIA_IF);
        System.out.println(BlankStaticFinal.VIA_TRY);
        System.out.println(BlankStaticFinal.VIA_LOOP);
        System.out.println(BlankStaticFinal.VIA_AFTER_THROW);
        System.out.println(BlankStaticFinal.WIDE);
        System.out.println(BlankStaticFinal.TEXT);
        System.out.println(BlankStaticFinal.FLAG);
        return;
    }
}
