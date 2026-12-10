package demo;

public class StraightArith {
    static int base;

    static {
        StraightArith.base = 3;
    }

    public StraightArith() {
        super();
        return;
    }

    static int add(int a, int b) {
        return a + b + StraightArith.base;
    }

    static int mix(int a, int b) {
        int sum = a + b;
        int product = sum * 2;
        int shifted = a << 2 ^ b >> 1;
        return product & 240 | shifted - b % 3;
    }

    static long widen(int x) {
        return (long) x * 3L;
    }

    static int locals(int n) {
        int a = n + 1;
        int b = a * 2;
        a = b - 3;
        return a + b;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(StraightArith.add(2, 3));
        java.io.PrintStream t1 = System.out;
        t1.println(StraightArith.add(10, -4));
        java.io.PrintStream t2 = System.out;
        t2.println(StraightArith.mix(5, 7));
        java.io.PrintStream t3 = System.out;
        t3.println(StraightArith.widen(7));
        java.io.PrintStream t4 = System.out;
        t4.println(StraightArith.locals(4));
        return;
    }
}
