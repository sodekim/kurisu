package demo;

/** T0 probe (P28): behaviour of the `$`-spelled output tree (ADR 0033). */
final class DollarNamesProbe {
    public static void main(String[] args) {
        System.out.println("B|" + DollarNames.inlineSelfReference());
        System.out.println("B|" + DollarNames.inlineLiteral());
        System.out.println("B|" + DollarNames.standaloneSelfReference());
        System.out.println("B|" + DollarNames.hostMember());
        System.out.println("B|" + A$B.name());
    }
}
