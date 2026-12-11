package demo;

import java.util.ArrayList;
import java.util.List;

public class GenericBridge implements Comparable<GenericBridge> {
    private final List<String> items = new ArrayList<String>();

    public void add(String item) {
        items.add(item);
    }

    public <T extends Number> void consume(T value) {
        System.out.println(value.intValue());
    }

    @Override
    public int compareTo(GenericBridge other) {
        return items.size() - other.items.size();
    }

    public static void main(String[] args) {
        GenericBridge first = new GenericBridge();
        GenericBridge second = new GenericBridge();
        first.add("a");
        first.add("b");
        second.add("c");
        first.consume(7);
        System.out.println(first.compareTo(second));
    }
}
