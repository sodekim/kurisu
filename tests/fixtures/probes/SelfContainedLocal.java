package demo;

/** T0 probe (P33): private-base inline and capture masking behaviour. */
final class SelfContainedLocalProbe {
    public static void main(String[] args) {
        System.out.println("B|" + SelfContainedLocal.privateBase());
        System.out.println("B|" + new SelfContainedLocal().renameShadow(5));
        System.out.println("B|" + new SelfContainedLocal().fieldShadow(7));
    }
}
