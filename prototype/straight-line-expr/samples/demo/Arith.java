package demo;

public class Arith {
    public static final int BASE = 3;

    public static int mix(int a, int b) {
        int sum = a + b * 2 - BASE;
        int bits = (sum & 0xF0) | (a << 2) ^ (b >> 1);
        return bits / 3 % 5;
    }

    public long widen(int a, long b) {
        long x = a * 1000L + b;
        x += a;
        return (x >>> 3) ^ (long) a;
    }

    public double real(double x, int n) {
        double y = x * 1.5 - (double) n;
        return -y / 2.0 + (double) (float) x;
    }

    public static float scaled(float f, int k) {
        return f * (float) k - 0.5f;
    }

    public int narrow(int v) {
        char c = (char) (v & 0x7FFF);
        byte b = (byte) (v >> 8);
        short s = (short) (v * 3);
        return c + b + s;
    }
}
