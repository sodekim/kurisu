package demo;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;

public class TryResourcesFinally {
    static int read(byte[] data) throws IOException {
        try (InputStream in = new ByteArrayInputStream(data)) {
            return in.read();
        } finally {
            System.out.print("");
        }
    }

    public static void main(String[] args) {
        byte[] data = {9};
        try {
            System.out.println(read(data));
        } catch (IOException e) {
            System.out.println("io");
        }
    }
}
