package demo;

public class Casts {
    public String narrow(Object o) {
        String s = (String) o;
        return s;
    }

    public int boxed(Integer n) {
        int v = n.intValue();
        Integer wrapped = Integer.valueOf(v + 1);
        return wrapped.intValue();
    }

    public boolean kind(Object o) {
        return o instanceof String;
    }

    public Class<?> klass() {
        Class<?> k = String.class;
        return k;
    }
}
