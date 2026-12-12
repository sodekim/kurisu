package demo;

/**
 * A user static initializer keeps this enum out of the simple `enum` form, so
 * `Color` is written as a degraded `final class` and `case RED:` cannot compile
 * (ADR 0021 §10).
 */
public enum Color {
    RED, GREEN;

    static int counter = 1;

    /**
     * A member class folds into `Color.java`: this switch lives in the same
     * output unit as the enum it selects on.
     */
    static class Picker {
        int pick(Color color) {
            switch (color) {
                case RED:
                    return 1;
                case GREEN:
                    return 2;
                default:
                    return 0;
            }
        }
    }
}
