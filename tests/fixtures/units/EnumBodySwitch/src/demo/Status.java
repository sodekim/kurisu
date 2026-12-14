package demo;

/**
 * An enum with constant bodies: ADR 0021 promotes it back to `enum` syntax, so
 * a cross-class `switch` on it may print `case LOW:` (ADR 0022 §6).
 */
public enum Status {
    LOW(1) {
        @Override
        int weight() {
            return 10;
        }
    },
    HIGH(2) {
        @Override
        int weight() {
            return 20;
        }
    };

    private final int level;

    Status(int level) {
        this.level = level;
    }

    int level() {
        return level;
    }

    abstract int weight();
}
