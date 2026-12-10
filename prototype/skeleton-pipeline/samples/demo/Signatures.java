package demo;

import java.io.IOException;
import java.io.Serializable;
import java.util.List;
import java.util.Map;

public abstract class Signatures<T extends Comparable<T> & Serializable> {

    public static final int ANSWER = 42;
    public static final String LABEL = "signatures";
    public static final char MARK = 'K';

    protected final T id;
    private byte[] bytes;
    int[][] grid;
    List<? extends T> items;
    Map<String, List<T[]>> index;
    Map.Entry<String, Integer> rawEntry;

    protected Signatures() {
        this.id = null;
    }

    protected Signatures(T id, byte[] bytes) {
        this.id = id;
        this.bytes = bytes;
    }

    public abstract T pick(List<? super T> sink) throws IOException;

    public static <R> R convert(R value, R fallback, String... rest) {
        return fallback;
    }

    public synchronized void touch(int[] a, long... more) throws IOException, InterruptedException {
    }

    native int nativeThing(char c, double d);

    public final Map.Entry<String, Integer> entry() {
        return rawEntry;
    }
}
