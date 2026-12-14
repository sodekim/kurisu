package demo;

/** T0 probe (P35): an anonymous class inlined into `static {}`. */
final class SelfContainedStaticInitProbe {
    public static void main(String[] args) {
        System.out.println("B|" + SelfContainedStaticInit.HOLDER.value());
    }
}
