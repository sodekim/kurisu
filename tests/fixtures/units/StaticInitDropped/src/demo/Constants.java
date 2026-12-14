package demo;

/**
 * P29 (ADR 0029 §4): an interface has no static initializer block, so every
 * `static final` store must fold back into its declaration. The prefix folds
 * while the statements are top-level stores to this interface's own fields;
 * the store to {@link Sink#value} is not one, so the fold stops there.
 *
 * <p>Only {@link #FOLDED} is observable by the probe: the values after the
 * stop are the ones the drop has to default, and the behaviour gate proves
 * "still compiles and runs", not semantic fidelity (ADR 0027 §3).
 */
public interface Constants {
    int FOLDED = compute(7);

    int AFTER_SIDE_EFFECT = (Sink.value = 3) + 4;

    int NEVER_FOLDED = 9;

    static int compute(int seed) {
        return seed * 2;
    }
}
