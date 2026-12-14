package demo;

/** T0 probe (P4): `run()` exercises the inlined accessors. */
final class AccessorInlineProbe {
    public static void main(String[] args) {
        System.out.println("B|I" + new AccessorInline().run());
    }
}
