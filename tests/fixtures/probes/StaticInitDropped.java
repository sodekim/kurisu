package demo;

/**
 * T0 probe (P29): only the value the prefix fold keeps is observable. The
 * fields past the stop are defaulted by the drop, so printing them would turn
 * a semantic concession of the ticket into a test failure (ADR 0027 §3).
 */
final class StaticInitDroppedProbe {
    public static void main(String[] args) {
        System.out.println("B|" + Constants.FOLDED + "/" + StaticInitDropped.MARK);
    }
}
