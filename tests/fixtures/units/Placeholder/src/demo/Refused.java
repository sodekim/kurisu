package demo;

/**
 * P13: a complex enum (its constant carries a constructor argument) with no
 * constant bodies cannot be written as `enum` syntax, so `rank()`'s call to the
 * enum-only API is a method placeholder (`Unrepresentable`, exit 4) while the
 * class itself is written and the tree stays complete (ADR 0025 §5).
 */
enum Refused {
    ONLY(3);

    final int value;

    Refused(int value) {
        this.value = value;
    }

    int value() {
        return value;
    }

    int rank() {
        return ordinal();
    }
}
