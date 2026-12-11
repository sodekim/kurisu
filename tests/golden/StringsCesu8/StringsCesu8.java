package demo;

public class StringsCesu8 {
    static final String ASCII = "kurisu";

    static final String ESCAPES = "q:\" b:\\ t:\t n:\n r:\r bs:\b ff:\f end";

    static final String BMP = "\u00e9\u4e16\u754c";

    static final String SUPPLEMENTARY = "\ud83d\ude00\ud83d\ude03";

    static final String UNPAIRED = "pre\ud800post";

    static final String EMPTY = "";

    static final String NUL = "a\u0000b\u007f";

    static final char CHAR_ESC = '\n';

    static final char CHAR_QUOTE = '\'';

    static final char CHAR_SURROGATE = '\ud800';

    public StringsCesu8() {
        super();
        return;
    }

    static int lengthOf(String s) {
        return s.length();
    }

    static int codeAt(String s, int index) {
        return s.charAt(index);
    }

    public static void main(String[] args) {
        System.out.println("kurisu");
        java.io.PrintStream t0 = System.out;
        t0.println("kurisu".length());
        java.io.PrintStream t1 = System.out;
        t1.println("q:\" b:\\ t:\t n:\n r:\r bs:\b ff:\f end".length());
        java.io.PrintStream t2 = System.out;
        t2.println(StringsCesu8.codeAt("q:\" b:\\ t:\t n:\n r:\r bs:\b ff:\f end", 2));
        java.io.PrintStream t3 = System.out;
        t3.println(StringsCesu8.codeAt("q:\" b:\\ t:\t n:\n r:\r bs:\b ff:\f end", 6));
        java.io.PrintStream t4 = System.out;
        t4.println("\u00e9\u4e16\u754c".length());
        java.io.PrintStream t5 = System.out;
        t5.println(StringsCesu8.codeAt("\u00e9\u4e16\u754c", 0));
        java.io.PrintStream t6 = System.out;
        t6.println(StringsCesu8.codeAt("\u00e9\u4e16\u754c", 1));
        java.io.PrintStream t7 = System.out;
        t7.println(StringsCesu8.codeAt("\u00e9\u4e16\u754c", 2));
        java.io.PrintStream t8 = System.out;
        t8.println("\ud83d\ude00\ud83d\ude03".length());
        java.io.PrintStream t9 = System.out;
        t9.println(StringsCesu8.codeAt("\ud83d\ude00\ud83d\ude03", 0));
        java.io.PrintStream t10 = System.out;
        t10.println(StringsCesu8.codeAt("\ud83d\ude00\ud83d\ude03", 1));
        java.io.PrintStream t11 = System.out;
        t11.println(StringsCesu8.codeAt("\ud83d\ude00\ud83d\ude03", 2));
        java.io.PrintStream t12 = System.out;
        t12.println(StringsCesu8.codeAt("\ud83d\ude00\ud83d\ude03", 3));
        java.io.PrintStream t13 = System.out;
        t13.println("pre\ud800post".length());
        java.io.PrintStream t14 = System.out;
        t14.println(StringsCesu8.codeAt("pre\ud800post", 0));
        java.io.PrintStream t15 = System.out;
        t15.println(StringsCesu8.codeAt("pre\ud800post", 3));
        java.io.PrintStream t16 = System.out;
        t16.println(StringsCesu8.codeAt("pre\ud800post", 4));
        java.io.PrintStream t17 = System.out;
        t17.println("".length());
        java.io.PrintStream t18 = System.out;
        t18.println("a\u0000b\u007f".length());
        java.io.PrintStream t19 = System.out;
        t19.println(StringsCesu8.codeAt("a\u0000b\u007f", 1));
        java.io.PrintStream t20 = System.out;
        t20.println(StringsCesu8.codeAt("a\u0000b\u007f", 3));
        System.out.println(10);
        System.out.println(39);
        System.out.println(55296);
        java.io.PrintStream t21 = System.out;
        t21.println("inline\u00e9".length());
        java.io.PrintStream t22 = System.out;
        t22.println("inline\ud83d\ude00".length());
        java.io.PrintStream t23 = System.out;
        t23.println("ctrl\u0001\u007f".length());
        return;
    }
}
