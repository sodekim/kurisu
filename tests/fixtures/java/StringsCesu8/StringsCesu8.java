package demo;

public class StringsCesu8 {
    static final String ASCII = "kurisu";
    static final String ESCAPES = "q:\" b:\\ t:\t n:\n r:\r bs:\b ff:\f end";
    static final String BMP = "\u00e9\u4e16\u754c";
    static final String SUPPLEMENTARY = "\uD83D\uDE00\uD83D\uDE03";
    static final String UNPAIRED = "pre\uD800post";
    static final String EMPTY = "";
    static final String NUL = "a\u0000b\u007f";
    static final char CHAR_ESC = '\n';
    static final char CHAR_QUOTE = '\'';
    static final char CHAR_SURROGATE = '\uD800';

    static int lengthOf(String s) {
        return s.length();
    }

    static int codeAt(String s, int index) {
        return s.charAt(index);
    }

    public static void main(String[] args) {
        System.out.println(ASCII);
        System.out.println(ASCII.length());
        System.out.println(ESCAPES.length());
        System.out.println(codeAt(ESCAPES, 2));
        System.out.println(codeAt(ESCAPES, 6));
        System.out.println(BMP.length());
        System.out.println(codeAt(BMP, 0));
        System.out.println(codeAt(BMP, 1));
        System.out.println(codeAt(BMP, 2));
        System.out.println(SUPPLEMENTARY.length());
        System.out.println(codeAt(SUPPLEMENTARY, 0));
        System.out.println(codeAt(SUPPLEMENTARY, 1));
        System.out.println(codeAt(SUPPLEMENTARY, 2));
        System.out.println(codeAt(SUPPLEMENTARY, 3));
        System.out.println(UNPAIRED.length());
        System.out.println(codeAt(UNPAIRED, 0));
        System.out.println(codeAt(UNPAIRED, 3));
        System.out.println(codeAt(UNPAIRED, 4));
        System.out.println(EMPTY.length());
        System.out.println(NUL.length());
        System.out.println(codeAt(NUL, 1));
        System.out.println(codeAt(NUL, 3));
        System.out.println((int) CHAR_ESC);
        System.out.println((int) CHAR_QUOTE);
        System.out.println((int) CHAR_SURROGATE);
        System.out.println("inline\u00e9".length());
        System.out.println("inline\uD83D\uDE00".length());
        System.out.println("ctrl\u0001\u007f".length());
    }
}
