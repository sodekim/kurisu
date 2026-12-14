package demo;

public class TryResourcesMulti {
    public TryResourcesMulti() {
        super();
        return;
    }

    static int two(byte[] first, byte[] second) throws java.io.IOException {
        int v7;
        try (java.io.InputStream a = (java.io.InputStream) new java.io.ByteArrayInputStream(first); java.io.InputStream b = (java.io.InputStream) new java.io.ByteArrayInputStream(second)) {
            int t0 = a.read();
            v7 = t0 + b.read();
        }
        int t6 = v7;
        return t6;
    }

    static int nonResource(int x) {
        int result = x;
        try {
            result = result + 1;
            return result;
        } finally {
            System.out.print("f");
        }
    }

    public static void main(String[] args) throws java.io.IOException {
        byte[] t0 = new byte[] { 3 };
        byte[] first = t0;
        byte[] t1 = new byte[] { 5 };
        byte[] second = t1;
        java.io.PrintStream t2 = System.out;
        t2.println(TryResourcesMulti.two(first, second));
        java.io.PrintStream t3 = System.out;
        t3.println(TryResourcesMulti.nonResource(41));
        return;
    }
}
