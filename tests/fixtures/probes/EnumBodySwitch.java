package demo;

/** T0 probe (P7). */
final class EnumBodySwitchProbe {
    public static void main(String[] args) {
        EnumBodySwitch unit = new EnumBodySwitch();
        System.out.println("B|" + unit.label(Status.LOW));
        System.out.println("B|" + unit.label(Status.HIGH));
    }
}
