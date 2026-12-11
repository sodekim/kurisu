package demo;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;

public class TryResourcesB {
    static int readFirst(byte[] data) throws IOException {
        try (InputStream in = new ByteArrayInputStream(data)) {
            return in.read();
        }
    }

    static void empty(InputStream in) throws IOException {
        try (InputStream z = in) {
        }
    }

    public static void main(String[] args) {
        byte[] data = {9, 8, 7};
        try {
            System.out.println(readFirst(data));
            empty(new ByteArrayInputStream(data));
        } catch (IOException e) {
            System.out.println("io " + e.getMessage());
        }
    }
}
