package edge;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

public class Generics<T extends Comparable<T>> implements Comparable<Generics<T>> {
    private final List<T> items = new ArrayList<T>();
    private Map<String, List<T>> index;

    public void add(T item) {
        items.add(item);
    }

    public <R extends Number> R pick(R first, R second, boolean useFirst) {
        return useFirst ? first : second;
    }

    public List<T> copy() {
        List<T> local = new ArrayList<T>();
        for (T item : items) {
            local.add(item);
        }
        return local;
    }

    @Override
    public int compareTo(Generics<T> other) {
        return items.size() - other.items.size();
    }

    public Map<String, List<T>> index() {
        return index;
    }
}
