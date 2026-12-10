package demo;

public class TypesCasts<T extends java.lang.Number> {
    T value;

    TypesCasts() {
        super();
        this.value = null;
        return;
    }

    T get() {
        return this.value;
    }

    static int charArg(int n) {
        return TypesCasts.consumes((char) n);
    }

    static int consumes(char c) {
        return c + 1;
    }

    static char narrow(int n) {
        return (char) n;
    }

    static Object upcast() {
        return "up";
    }

    static int downcastLength(Object o) {
        String s = (String) o;
        return s.length();
    }

    static String noCastNull() {
        return null;
    }

    static Integer box(int n) {
        return n;
    }

    static int unbox(Integer n) {
        return n;
    }

    static java.util.List<java.lang.String> emptyList() {
        return java.util.Collections.emptyList();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(TypesCasts.charArg(65));
        java.io.PrintStream t1 = System.out;
        t1.println(TypesCasts.narrow(66));
        java.io.PrintStream t2 = System.out;
        t2.println(TypesCasts.upcast());
        java.io.PrintStream t3 = System.out;
        t3.println(TypesCasts.downcastLength("abc"));
        java.io.PrintStream t4 = System.out;
        t4.println(TypesCasts.noCastNull());
        java.io.PrintStream t5 = System.out;
        t5.println(TypesCasts.box(3));
        java.io.PrintStream t6 = System.out;
        t6.println(TypesCasts.unbox(4));
        java.io.PrintStream t7 = System.out;
        t7.println(TypesCasts.emptyList().size());
        return;
    }
}
