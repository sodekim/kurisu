package demo;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;

/** T0 probe (P2): the fixture prints through its own `println`, so the probe only prefixes the lines. */
final class FoldAnonProbe {
    public static void main(String[] args) throws Exception {
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        PrintStream original = System.out;
        System.setOut(new PrintStream(buffer, true, "UTF-8"));
        try {
            new FoldAnon().make(6).run();
        } finally {
            System.setOut(original);
        }
        for (String line : buffer.toString("UTF-8").split("\n")) {
            if (line.endsWith("\r")) {
                line = line.substring(0, line.length() - 1);
            }
            if (!line.isEmpty()) {
                System.out.println("B|" + line);
            }
        }
    }
}
