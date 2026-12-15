package demo;

/** T0 probe (P30): both anonymous classes keep the base's visible arguments. */
final class AnonInnerBaseProbe {
    public static void main(String[] args) {
        System.out.println("B|A" + new AnonInnerBase().run(3));
    }
}
