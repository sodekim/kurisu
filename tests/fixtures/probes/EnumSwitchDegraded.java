package demo;

/**
 * T0 probe (P19): both switches select on the degraded `Color`, so both `pick`
 * methods are `EnumSwitchUnresolved` placeholders that print a fixed throw. The
 * probe only calls the healthy side (a plain method and a static field the
 * recompiled `<clinit>` still sets), which is what the behaviour gate compares.
 */
final class EnumSwitchDegradedProbe {
    public static void main(String[] args) {
        System.out.println("B|" + new EnumSwitchDegraded().healthy(41));
        System.out.println("B|" + Color.counter);
    }
}
