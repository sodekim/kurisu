package demo;

/** T0 probe (P6). */
final class EnumSwitchCrossProbe {
    public static void main(String[] args) {
        EnumSwitchCross unit = new EnumSwitchCross();
        System.out.println("B|" + unit.run(Color.GREEN));
        System.out.println("B|" + unit.run(Color.BLUE));
        System.out.println("B|" + unit.run(Color.RED));
    }
}
