package demo;

import java.io.ByteArrayInputStream;
import java.io.Closeable;
import java.io.IOException;
import java.io.InputStream;

public class TryResources {
    static int readFirst(byte[] data) throws IOException {
        try (InputStream in = new ByteArrayInputStream(data)) {
            return in.read();
        }
    }

    static void copyOne(Closeable source, Closeable sink) throws IOException {
        try (Closeable z = source) {
            sink.close();
        }
    }

    static void empty(Closeable c) throws IOException {
        try (Closeable z = c) {
        }
    }

    static int withCatch(byte[] data) {
        try (InputStream in = new ByteArrayInputStream(data)) {
            return in.read();
        } catch (IOException e) {
            return -1;
        }
    }

    public static void main(String[] args) {
        byte[] data = {42, (byte) 200};
        try {
            System.out.println(readFirst(data));
            copyOne(new ByteArrayInputStream(data), new ByteArrayInputStream(data));
            empty(new ByteArrayInputStream(data));
            System.out.println(withCatch(data));
        } catch (IOException e) {
            System.out.println("io " + e.getMessage());
        }
    }
}
