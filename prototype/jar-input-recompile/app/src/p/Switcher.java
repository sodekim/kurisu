package p;

public class Switcher {
    public static String describe(Color c) {
        switch (c) {
            case RED:
                return "warm";
            case GREEN:
                return "go";
            default:
                return "other";
        }
    }
}
