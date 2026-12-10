package edge;

public class BitOps {
    public static int bits(int a, int b) {
        int c = a & b;
        c |= a ^ b;
        c <<= 3;
        c >>= 2;
        c >>>= 1;
        c = ~c;
        return c;
    }

    public static long longs(long a, long b) {
        return (a << 40) | (b & 0xffffffffL);
    }

    public static byte narrow(int value) {
        byte b = (byte) value;
        short s = (short) value;
        char c = (char) value;
        return (byte) (b + s + c);
    }

    public static boolean compare(int a, int b) {
        return a < b || a <= b || a > b || a >= b || a == b || a != b;
    }

    public static int arithmetic(int a, int b) {
        return a + b - a * b / (b + 1) % 7;
    }
}
