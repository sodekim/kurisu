package demo;

public class GenericBridge implements java.lang.Comparable<demo.GenericBridge> {
    private final java.util.List<java.lang.String> items = (java.util.List) new java.util.ArrayList();

    public GenericBridge() {
        super();
        return;
    }

    public void add(String item) {
        boolean t0 = this.items.add(item);
        return;
    }

    public <T extends java.lang.Number>void consume(T value) {
        java.io.PrintStream t0 = System.out;
        t0.println(value.intValue());
        return;
    }

    public int compareTo(GenericBridge other) {
        int t0 = this.items.size();
        return t0 - other.items.size();
    }

    public static void main(String[] args) {
        GenericBridge first = new GenericBridge();
        GenericBridge second = new GenericBridge();
        first.add("a");
        first.add("b");
        second.add("c");
        first.consume((Number) Integer.valueOf(7));
        java.io.PrintStream t0 = System.out;
        t0.println(first.compareTo(second));
        return;
    }
}
