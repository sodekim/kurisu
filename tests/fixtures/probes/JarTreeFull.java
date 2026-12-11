package demo;

/** T0 probe (P12): the jar tree's entry point; the probe is never decompiled. */
final class JarTreeFullProbe {
    public static void main(String[] args) {
        TreeTop top = new TreeTop();
        System.out.println("B|" + top.run(5));
        System.out.println("B|" + top.deferred(2).get());
        System.out.println("B|" + new TreeSecond().run(3));
    }
}
