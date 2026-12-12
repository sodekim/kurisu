package demo;

public enum EnumBodyAccess {
    ONE {
        int value() {
            return 41;
        }
    },
    TWO {
        int value() {
            return 42;
        }
    };

    private static final int secret = 40;

    private EnumBodyAccess() {
        return;
    }

    abstract int value();

    static int secret() {
        return 40;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyAccess.ONE.value());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyAccess.TWO.value());
        java.io.PrintStream t2 = System.out;
        t2.println(EnumBodyAccess.secret());
        return;
    }
}
