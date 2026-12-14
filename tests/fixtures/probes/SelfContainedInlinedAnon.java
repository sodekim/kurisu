package demo;

/** T0 probe (P34): a use point inside an already-inlined anonymous body. */
final class SelfContainedInlinedAnonProbe {
    public static void main(String[] args) {
        System.out.println("B|" + SelfContainedInlinedAnon.factory().make().size());
        System.out.println("B|" + new SelfContainedInlinedAnon().anonFieldShadow(7));
    }
}
