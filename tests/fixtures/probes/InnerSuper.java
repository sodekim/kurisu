package demo;

/** T0 probe (P20): the member classes are package-private, the probe shares the package. */
final class InnerSuperProbe {
    public static void main(String[] args) {
        System.out.println("B|S" + new InnerSuper().run());
    }
}
