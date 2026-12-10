package demo;

import java.util.List;

public class Calls {
    public static int twice(int v) {
        return v * 2;
    }

    public int apply(int v) {
        return twice(v) + Math.abs(v - 7);
    }

    public String join(String a, String b) {
        return a.concat(b).trim();
    }

    public void invokeOn(List<String> list, String s) {
        list.add(s);
        list.clear();
    }

    public int size(List<String> list) {
        return list.size() + list.indexOf("x");
    }
}
