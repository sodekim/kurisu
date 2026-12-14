package demo;

/**
 * P13's healthy class: the probe observes the degraded enum through it, so the
 * placeholder method is never called and the behaviour diff stays meaningful.
 */
public class Placeholder {
    public static int refusedValue() {
        return Refused.ONLY.value();
    }

    public static String tag() {
        return "P" + refusedValue();
    }
}
