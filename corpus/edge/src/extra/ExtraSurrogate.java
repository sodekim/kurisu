package edge;

public class ExtraSurrogate {
    public static final String HIGH = "a\uD800b";
    public static final String LOW = "c\uDC00d";
    public static final String BOTH = "\uD800\uDC00";

    public static String value(int index) {
        switch (index) {
            case 0: return HIGH;
            case 1: return LOW;
            default: return BOTH;
        }
    }
}
