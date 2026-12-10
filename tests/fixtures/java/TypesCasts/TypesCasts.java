package demo;

import java.util.Collections;
import java.util.List;

public class TypesCasts<T extends Number> {
    T value;

    TypesCasts() {
        this.value = null;
    }

    T get() {
        return value;
    }

    static int charArg(int n) {
        return consumes((char) n);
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

    static List<String> emptyList() {
        return Collections.emptyList();
    }

    public static void main(String[] args) {
        System.out.println(charArg(65));
        System.out.println(narrow(66));
        System.out.println(upcast());
        System.out.println(downcastLength("abc"));
        System.out.println(noCastNull());
        System.out.println(box(3));
        System.out.println(unbox(Integer.valueOf(4)));
        System.out.println(emptyList().size());
    }
}
