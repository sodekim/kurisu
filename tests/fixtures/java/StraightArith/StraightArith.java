package demo;

public class StraightArith {
    static int base = 3;

    static int add(int a, int b) {
        return a + b + base;
    }

    static int mix(int a, int b) {
        int sum = a + b;
        int product = sum * 2;
        int shifted = (a << 2) ^ (b >> 1);
        return (product & 0xF0) | shifted - b % 3;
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
        System.out.println(add(2, 3));
        System.out.println(add(10, -4));
        System.out.println(mix(5, 7));
        System.out.println(widen(7));
        System.out.println(locals(4));
    }
}
