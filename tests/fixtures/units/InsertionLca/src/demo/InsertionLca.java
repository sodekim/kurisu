package demo;

/**
 * B2: one local class used from two `switch` branches and another used from a
 * `try` body and its `catch` body. The declaration belongs to the lowest
 * common block (before the `switch` / `try`), never inside one branch.
 *
 * `branch` and `loop` keep the shapes the rule already placed correctly: one
 * `if` arm and one loop body, so the declaration may stay inside them.
 */
public class InsertionLca {
    static int pick(final int k) {
        class Probe {
            int value() {
                return k * 2;
            }
        }
        switch (k) {
            case 1:
                return new Probe().value();
            case 2:
                return new Probe().value() + 10;
            default:
                return new Probe().value() + 100;
        }
    }

    static int guard(final int k) {
        class Guard {
            int value() {
                return k + 1;
            }
        }
        try {
            if (k < 0) {
                throw new IllegalStateException("negative");
            }
            return new Guard().value();
        } catch (IllegalStateException error) {
            return new Guard().value() + 1000;
        }
    }

    static int branch(final int k) {
        class InBranch {
            int value() {
                return k + 4;
            }
        }
        int out = 0;
        if (k > 0) {
            out = new InBranch().value();
        }
        return out;
    }

    static int loop(final int k) {
        class InLoop {
            int value() {
                return k * 3;
            }
        }
        int sum = 0;
        for (int i = 0; i < k; i++) {
            sum += new InLoop().value();
        }
        return sum;
    }

    public static void main(String[] args) {
        System.out.println(
                "L"
                        + pick(0)
                        + ","
                        + pick(1)
                        + ","
                        + pick(2)
                        + ","
                        + guard(-1)
                        + ","
                        + branch(2)
                        + ","
                        + branch(-2)
                        + ","
                        + loop(3));
    }
}
