package edge;

public class Strings {
    public static final String EMPTY = "";
    public static final String ESCAPES = "\t\n\r\"'\\";
    public static final String UNICODE = "\u00e9\u4e2d\u6587";
    public static final String SUPPLEMENTARY = "\ud83d\ude00";

    public static String concat(int value, Object object) {
        return "v=" + value + ", o=" + object + ", ok";
    }

    public static String chars() {
        char a = 'a';
        char b = '\u4e2d';
        char c = '\n';
        return "" + a + b + c;
    }

    public static String numbers() {
        return "" + Integer.MIN_VALUE + "/" + Long.MAX_VALUE + "/"
                + Float.NaN + "/" + Double.POSITIVE_INFINITY + "/" + 1.5e10;
    }

    public static String interned() {
        String a = "literal";
        String b = "lit" + "eral";
        return a == b ? "same" : "different";
    }
}
