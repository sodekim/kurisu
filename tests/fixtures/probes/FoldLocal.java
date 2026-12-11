package demo;

/** T0 probe (P1): an observer in the fixture's package, never decompiled. */
final class FoldLocalProbe {
    public static void main(String[] args) {
        System.out.println("B|" + new FoldLocal().run(3));
    }
}
