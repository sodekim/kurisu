package edge;

public enum Enums {
    ALPHA(1, "a"),
    BETA(2, "b"),
    GAMMA(3, "c");

    private final int code;
    private final String label;

    Enums(int code, String label) {
        this.code = code;
        this.label = label;
    }

    public int code() {
        return code;
    }

    public String label() {
        return label;
    }

    public static Enums fromCode(int code) {
        for (Enums value : values()) {
            if (value.code == code) {
                return value;
            }
        }
        return ALPHA;
    }
}
