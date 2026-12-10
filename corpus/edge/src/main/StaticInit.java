package edge;

public class StaticInit {
    public static final int CONSTANT = 41;
    public static final String NAME = "static";
    public static final long BIG = 1234567890123L;
    public static final double HALF = 0.5;
    public static final boolean FLAG = true;
    public static final char LETTER = 'z';

    public static int computed;
    public static String text;

    static {
        computed = CONSTANT + 1;
        text = NAME + computed;
    }

    public static int get() {
        return computed;
    }
}
