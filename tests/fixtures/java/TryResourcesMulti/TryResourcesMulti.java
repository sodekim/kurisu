package demo;

import java.io.ByteArrayInputStream;
import java.io.IOException;
import java.io.InputStream;

/**
 * P26: multi-resource try-with-resources (ADR 0030 §4). javac emits one try
 * per resource; the two adjacent layers must fold into one
 * `try (InputStream a = ...; InputStream b = ...)` header rather than half
 * folding (which leaves the inner resource out of scope). The second method
 * is a plain try/finally with no resources and must keep that shape.
 */
public class TryResourcesMulti {
    static int two(byte[] first, byte[] second) throws IOException {
        try (InputStream a = new ByteArrayInputStream(first);
                InputStream b = new ByteArrayInputStream(second)) {
            return a.read() + b.read();
        }
    }

    static int nonResource(int x) {
        int result = x;
        try {
            result = result + 1;
        } finally {
            System.out.print("f");
        }
        return result;
    }

    public static void main(String[] args) throws IOException {
        byte[] first = { 3 };
        byte[] second = { 5 };
        System.out.println(two(first, second));
        System.out.println(nonResource(41));
    }
}
