package demo;

public class EnumSwitch {
    enum Color {
        RED, GREEN
    }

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
}
