package demo;

public class TryResourcesFinally {
    public TryResourcesFinally() {
        super();
        return;
    }

    static int read(byte[] data) throws java.io.IOException {
        int v3;
        try {
            try (java.io.InputStream in = (java.io.InputStream) new java.io.ByteArrayInputStream(data)) {
                v3 = in.read();
            }
        } finally {
            System.out.print("");
        }
        System.out.print("");
        int t0 = v3;
        return t0;
    }

    public static void main(String[] args) {
        byte[] t0 = new byte[] { 9 };
        byte[] data = t0;
        try {
            java.io.PrintStream t1 = System.out;
            t1.println(TryResourcesFinally.read(data));
        } catch (java.io.IOException e) {
            System.out.println("io");
        }
        return;
    }
}
