package demo;

/**
 * N21 (ADR 0035 §2): a class that is not self-contained and cannot inline
 * (a local class extending the host's non-static private member class) is
 * dropped with `StandaloneIllegal`; the host still prints its name, so the
 * whole output unit fails with the same code and writes no dangling reference.
 */
public class StandaloneNotSelfContained {
    private class Hidden {
        int hidden() {
            return 2;
        }
    }

    int run() {
        class Local extends Hidden {
            Local() {
                super();
            }

            int value() {
                return hidden() + 1;
            }
        }
        Local local = new Local();
        return local.value();
    }
}
