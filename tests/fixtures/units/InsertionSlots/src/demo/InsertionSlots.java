package demo;

import java.io.Closeable;

/**
 * B7: the expression slots that run before a statement's own body — the `for`
 * initializer, the `for` updater and the try-with-resources initializer — must
 * see the local class just like the body does.
 *
 * `forHeaderOnly` is the reference-count symptom: today the header use is
 * invisible, so the class looks unused and is written standalone. The other
 * three have a body use too, so they do inline — into the body, which runs
 * after the header expression.
 */
public class InsertionSlots {
    static int forHeaderOnly(final int k) {
        class Tally {
            int value() {
                return k * 2;
            }
        }
        int sum = 0;
        for (int i = new Tally().value(); i < 12; i++) {
            sum += i;
        }
        return sum;
    }

    static int forInit(final int k) {
        class Probe {
            int value() {
                return k + 3;
            }
        }
        int sum = 0;
        for (int i = new Probe().value(); i < 12; i++) {
            sum += new Probe().value();
        }
        return sum;
    }

    static int forUpdate(final int k) {
        class Stepper {
            int step() {
                return k;
            }
        }
        int sum = 0;
        for (int i = 0; i < 12; i += new Stepper().step()) {
            sum += new Stepper().step();
        }
        return sum;
    }

    static int tryResources(final int k) {
        class Reserve implements Closeable {
            int value() {
                return k + 1;
            }

            public void close() {
            }
        }
        int sum = 0;
        try (Reserve resource = new Reserve()) {
            sum += resource.value() + new Reserve().value();
        }
        return sum;
    }

    public static void main(String[] args) {
        System.out.println(
                forHeaderOnly(3)
                        + ","
                        + forInit(1)
                        + ","
                        + forUpdate(2)
                        + ","
                        + tryResources(4));
    }
}
