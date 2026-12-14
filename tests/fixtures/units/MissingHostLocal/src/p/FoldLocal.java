package p;

/**
 * N10: the mutation removes this host's classfile and keeps the local class. A
 * local class whose host is absent cannot be inlined and must not invent a host
 * (`LocalClassUnhosted`, exit 6, ADR 0015 §9).
 */
public class FoldLocal {
    int base = 10;

    int run(final int add) {
        class Local {
            int value() {
                return base + add;
            }
        }
        return new Local().value();
    }
}
