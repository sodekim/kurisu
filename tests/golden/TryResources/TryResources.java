package demo;

public class TryResources {
    public TryResources() {
        super();
        return;
    }

    static int readFirst(byte[] data) throws java.io.IOException {
        try (java.io.InputStream in = (java.io.InputStream) new java.io.ByteArrayInputStream(data)) {
            int v3 = in.read();
            int t0 = v3;
            return t0;
        }
    }

    static void copyOne(java.io.Closeable source, java.io.Closeable sink) throws java.io.IOException {
        try (java.io.Closeable z = source) {
            sink.close();
            return;
        }
    }

    static void empty(java.io.Closeable c) throws java.io.IOException {
        try (java.io.Closeable z = c) {
        }
        return;
    }

    static int withCatch(byte[] data) {
        int v4;
        try {
            java.io.InputStream in = (java.io.InputStream) new java.io.ByteArrayInputStream(data);
            Object v2 = null;
            try {
                v4 = in.read();
                if (!(in == null)) {
                    if (v2 == null) {
                        in.close();
                    } else {
                        try {
                            in.close();
                        } catch (Throwable v6) {
                            ((Throwable) v2).addSuppressed(v6);
                        }
                    }
                }
            } catch (Throwable v5) {
                Throwable v3 = v5;
                if (in == null) {
                } else {
                    if (v2 == null) {
                        in.close();
                    } else {
                        in.close();
                    }
                }
                throw v5;
            }
        } catch (java.io.IOException e) {
            return -1;
        }
        int t0 = v4;
        return t0;
    }

    public static void main(String[] args) {
        byte[] t0 = new byte[2];
        t0[0] = 42;
        t0[1] = -56;
        byte[] data = t0;
        try {
            java.io.PrintStream t1 = System.out;
            t1.println(TryResources.readFirst(data));
            java.io.ByteArrayInputStream t2 = new java.io.ByteArrayInputStream(data);
            TryResources.copyOne((java.io.Closeable) t2, (java.io.Closeable) new java.io.ByteArrayInputStream(data));
            TryResources.empty((java.io.Closeable) new java.io.ByteArrayInputStream(data));
            java.io.PrintStream t3 = System.out;
            t3.println(TryResources.withCatch(data));
        } catch (java.io.IOException e) {
            java.io.PrintStream t4 = System.out;
            StringBuilder t5 = new StringBuilder().append("io ");
            t4.println(t5.append(e.getMessage()).toString());
        }
        return;
    }
}
