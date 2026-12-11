package edge;

public class ExtraBridge implements Comparable<ExtraBridge> {
    private final int value;

    public ExtraBridge(int value) {
        this.value = value;
    }

    @Override
    public int compareTo(ExtraBridge other) {
        return Integer.compare(value, other.value);
    }

    public int value() {
        return value;
    }
}
