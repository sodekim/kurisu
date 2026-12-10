package edge;

public class EnumSwitch {
    public static int value(Enums e) {
        switch (e) {
            case ALPHA: return 1;
            case BETA: return 2;
            default: return 3;
        }
    }

    public static String label(Enums e) {
        String result;
        switch (e) {
            case ALPHA:
                result = "first";
                break;
            case GAMMA:
                result = "last";
                break;
            default:
                result = "middle";
        }
        return result;
    }
}
