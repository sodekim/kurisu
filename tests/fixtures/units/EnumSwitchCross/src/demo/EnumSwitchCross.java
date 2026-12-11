package demo;

public class EnumSwitchCross {
    int pick(Color color) {
        switch (color) {
            case RED:
                return 1;
            case GREEN:
                return 2;
            default:
                return 0;
        }
    }

    class Picker {
        String name(Color color) {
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

    String run(Color color) {
        Picker picker = new Picker();
        return picker.name(color) + pick(color);
    }

    public static void main(String[] args) {
        EnumSwitchCross unit = new EnumSwitchCross();
        System.out.println("X" + unit.run(Color.GREEN));
        System.out.println("Y" + unit.run(Color.BLUE));
        System.out.println("Z" + unit.run(Color.RED));
    }
}
