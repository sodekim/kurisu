package demo;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;

/** T0 probe (P9): the constructors print, so the probe prefix-captures them. */
final class CaptureUnusedProbe {
    public static void main(String[] args) throws Exception {
        CaptureUnused unit = new CaptureUnused();
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        PrintStream original = System.out;
        System.setOut(new PrintStream(buffer, true, "UTF-8"));
        int result;
        try {
            result = unit.multi(2);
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
        System.out.println("B|r" + result);
        unit.unused(1);
    }
}
