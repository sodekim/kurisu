package demo;

/** T0 probe (P3): the member class is package-private, the probe shares the package. */
final class FoldMemberProbe {
    public static void main(String[] args) {
        System.out.println("B|M" + new FoldMember.Inner().boost(5));
    }
}
