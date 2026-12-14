package demo;

public class NewArrayOperand {
    public NewArrayOperand() {
        super();
        return;
    }

    static void store(byte[] p) {
        (new byte[1][])[0] = p;
        return;
    }

    static int read() {
        return (new int[3])[0];
    }

    static int initializer() {
        int[] t0 = new int[] { 1, 2 };
        return t0[0];
    }

    static int length() {
        return new int[3].length;
    }

    public static void main(String[] args) {
        byte[] t0 = new byte[] { 7 };
        byte[] p = t0;
        NewArrayOperand.store(p);
        java.io.PrintStream t1 = System.out;
        t1.println(NewArrayOperand.read() + " " + NewArrayOperand.initializer() + " " + NewArrayOperand.length());
        return;
    }
}
