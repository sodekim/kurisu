package demo;

public class EnumSwitchCross {
    public EnumSwitchCross() {
        super();
        return;
    }

    int pick(demo.Color color) {
        switch (color) {
            case RED:
                return 1;
            case GREEN:
                return 2;
            default:
                return 0;
        }
    }

    String run(demo.Color color) {
        demo.EnumSwitchCross.Picker picker = new demo.EnumSwitchCross.Picker();
        return picker.name(color) + this.pick(color);
    }

    public static void main(String[] args) {
        EnumSwitchCross unit = new EnumSwitchCross();
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("X");
        t0.println(t1.append(unit.run(demo.Color.GREEN)).toString());
        java.io.PrintStream t2 = System.out;
        StringBuilder t3 = new StringBuilder().append("Y");
        t2.println(t3.append(unit.run(demo.Color.BLUE)).toString());
        java.io.PrintStream t4 = System.out;
        StringBuilder t5 = new StringBuilder().append("Z");
        t4.println(t5.append(unit.run(demo.Color.RED)).toString());
        return;
    }

    class Picker {
        Picker() {
            super();
            return;
        }

        String name(demo.Color color) {
            switch (color) {
                case BLUE:
                    return "blue";
                case GREEN:
                    return "green";
                default:
                    return "other";
            }
        }
    }
}
