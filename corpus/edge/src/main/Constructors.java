package edge;

public class Constructors {
    private final int base;
    private int extra;
    private final String label;

    public Constructors() {
        this(1, "default");
    }

    public Constructors(int base) {
        this(base, "one");
    }

    public Constructors(int base, String label) {
        super();
        this.base = base;
        this.label = label;
        this.extra = base * 2;
    }

    public int total() {
        return base + extra;
    }

    public String label() {
        return label;
    }
}
