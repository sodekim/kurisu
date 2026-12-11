package demo;

public class EnumSwitchKept {
    private static final int[] $SwitchMap$demo$Color = new int[3];

    static {
        $SwitchMap$demo$Color[0] = 1;
        $SwitchMap$demo$Color[1] = 2;
        $SwitchMap$demo$Color[2] = 3;
    }

    private String pick(Color color) {
        switch ($SwitchMap$demo$Color[color.ordinal()]) {
            case 1:
                return "r";
            case 2:
                return "g";
            default:
                return "?";
        }
    }

    String run(Color color) {
        return "S" + pick(color);
    }

    public static void main(String[] args) {
        EnumSwitchKept unit = new EnumSwitchKept();
        System.out.println(unit.run(Color.RED));
        System.out.println(unit.run(Color.GREEN));
        System.out.println(unit.run(Color.BLUE));
    }
}
