package demo;

import java.lang.reflect.Field;

/**
 * T0 probe (P12): the jar tree's entry point; the probe is never decompiled.
 * The lambda-body standalone fallback prints its identity group, which the
 * `LocalClassInLambda` diagnostic couples it to (ADR 0019 §6.2).
 */
final class JarTreeFullProbe {
    public static void main(String[] args) throws Exception {
        TreeTop top = new TreeTop();
        System.out.println("B|" + top.run(5));
        System.out.println("B|" + top.deferred(2).get());
        System.out.println("B|" + new TreeSecond().run(3));
        Class<?> fallback = Class.forName("demo.TreeTop$1InLambda");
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
