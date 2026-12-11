package demo;

import java.util.ArrayList;
import java.util.List;

public class GenericsEdge<T extends Comparable<T>> {
    private final List<T> items = new ArrayList<T>();

    public void add(T item) {
        items.add(item);
    }

    public List<T> copy() {
        List<T> local = new ArrayList<T>();
        for (T item : items) {
            local.add(item);
        }
        return local;
    }

    public static void main(String[] args) {
        GenericsEdge<String> edge = new GenericsEdge<String>();
        edge.add(null);
        edge.add(null);
        System.out.println(edge.copy().size());
    }
}
