package demo;

/**
 * Both switches select on {@link Color}, which this run writes as a degraded
 * `final class`: `case RED:` would not compile, so both must become method
 * placeholders with `EnumSwitchUnresolved` (ADR 0021 §10, ADR 0022 §5).
 */
public class EnumSwitchDegraded {
    int pick(Color color) {
        switch (color) {
            case RED:
                return 10;
            case GREEN:
                return 20;
            default:
                return 0;
        }
    }

    /** Never refused: the probe observes the healthy side of the same class. */
    int healthy(int value) {
        return value + 1;
    }

    public static void main(String[] args) {
        Color.Picker picker = new Color.Picker();
        System.out.println("A" + picker.pick(Color.RED));
        System.out.println("B" + new EnumSwitchDegraded().pick(Color.GREEN));
    }
}
