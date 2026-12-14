package demo;

import java.io.ByteArrayOutputStream;
import java.io.PrintStream;
import java.lang.reflect.Field;

/**
 * T0 probe (P8): the fallback class prints from inside the lambda body, plus
 * the identity group the standalone fallback diagnostic couples it to
 * (ADR 0019 §6.2).
 */
final class LocalInLambdaProbe {
    public static void main(String[] args) throws Exception {
        ByteArrayOutputStream buffer = new ByteArrayOutputStream();
        PrintStream original = System.out;
        System.setOut(new PrintStream(buffer, true, "UTF-8"));
        try {
            new LocalInLambda().make(5).run();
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
        Class<?> fallback = Class.forName("demo.LocalInLambda$1InLambda");
        System.out.println("N|" + fallback.getName());
        System.out.println("R|top=" + (fallback.getEnclosingClass() == null));
        System.out.println("R|anonymous=" + fallback.isAnonymousClass());
        System.out.println("R|local=" + fallback.isLocalClass());
        System.out.println("R|simple=" + fallback.getSimpleName());
        Field outer = null;
        for (Field field : fallback.getDeclaredFields()) {
            if (field.getName().startsWith("this$")) {
                outer = field;
            }
        }
        System.out.println("R|outer=" + (outer != null));
        System.out.println("R|outerSynthetic=" + (outer != null && outer.isSynthetic()));
    }
}
