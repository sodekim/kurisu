package demo;

public class NewArrayOperand {
    static void store(byte[] p) {
        (new byte[1][])[0] = p;
    }

    static int read() {
        return (new int[3])[0];
    }

    static int initializer() {
        return new int[] { 1, 2 }[0];
    }

    static int length() {
        return new int[3].length;
    }

    public static void main(String[] args) {
        byte[] p = new byte[] { 7 };
        store(p);
        System.out.println(read() + " " + initializer() + " " + length());
    }
}
