package demo;

public class EnumSwitchKept {
    private static final int[] $SwitchMap$demo$Color;

    static {
        $SwitchMap$demo$Color = new int[3];
        EnumSwitchKept.$SwitchMap$demo$Color[0] = 1;
        EnumSwitchKept.$SwitchMap$demo$Color[1] = 2;
        EnumSwitchKept.$SwitchMap$demo$Color[2] = 3;
    }

    public EnumSwitchKept() {
        super();
        return;
    }

    private String pick(demo.Color color) {
        int[] t0 = EnumSwitchKept.$SwitchMap$demo$Color;
        switch (t0[color.ordinal()]) {
            case 1:
                return "r";
            case 2:
                return "g";
            default:
                return "?";
        }
    }

    String run(demo.Color color) {
        StringBuilder t0 = new StringBuilder().append("S");
        return t0.append(this.pick(color)).toString();
    }

    public static void main(String[] args) {
        EnumSwitchKept unit = new EnumSwitchKept();
        java.io.PrintStream t0 = System.out;
        t0.println(unit.run(demo.Color.RED));
        java.io.PrintStream t1 = System.out;
        t1.println(unit.run(demo.Color.GREEN));
        java.io.PrintStream t2 = System.out;
        t2.println(unit.run(demo.Color.BLUE));
        return;
    }
}
