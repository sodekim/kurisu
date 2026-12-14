package p;

/**
 * N9: the mutation removes this host's classfile and keeps the member. A member
 * class without its host has nowhere to live (`MissingHost`, exit 6, ADR 0015
 * §9) — the host shell is never synthesized in a batch.
 */
public class FoldMember {
    static int total = 1;

    static class Inner {
        int boost(final int x) {
            return x + total;
        }
    }
}
