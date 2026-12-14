package demo;

/**
 * P29: a class carrying a blank `static final` whose `static {}` the pipeline
 * would have to drop. The pair is what makes the unit interesting: the
 * interface is degraded (prefix fold stops at {@link Sink#value}) while the
 * class beside it is written unchanged (ADR 0029 §3/§4).
 */
public final class StaticInitDropped {
    static final int MARK = Constants.compute(5);

    private StaticInitDropped() {
    }
}
