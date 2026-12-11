package demo;

/**
 * The cross-class `switch` half of P7: the selector is an enum this run writes
 * with `enum` syntax, so `case LOW:` is legal and the `$SwitchMap$` holder must
 * never be printed (ADR 0021 + ADR 0022).
 */
public class EnumBodySwitch {
    String label(Status status) {
        switch (status) {
            case LOW:
                return "low" + status.level();
            case HIGH:
                return "high" + status.weight();
            default:
                return "?";
        }
    }
}
