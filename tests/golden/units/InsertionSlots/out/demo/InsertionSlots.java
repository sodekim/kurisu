package demo;

public class InsertionSlots {
    public InsertionSlots() {
        super();
        return;
    }

    static int forHeaderOnly(int k) {
        int sum = 0;
        class Tally {
            Tally() {
                super();
                return;
            }

            int value() {
                return k * 2;
            }
        }
        for (int i = new Tally().value(); !(i >= 12); i++) {
            sum += i;
        }
        return sum;
    }

    static int forInit(int k) {
        int sum = 0;
        class Probe {
            Probe() {
                super();
                return;
            }

            int value() {
                return k + 3;
            }
        }
        for (int i = new Probe().value(); !(i >= 12); i++) {
            sum += new Probe().value();
        }
        return sum;
    }

    static int forUpdate(int k) {
        int sum = 0;
        class Stepper {
            Stepper() {
                super();
                return;
            }

            int step() {
                return k;
            }
        }
        for (int i = 0; !(i >= 12); i += new Stepper().step()) {
            sum += new Stepper().step();
        }
        return sum;
    }

    static int tryResources(int k) {
        int sum = 0;
        class Reserve implements java.io.Closeable {
            Reserve() {
                super();
                return;
            }

            int value() {
                return k + 1;
            }

            public void close() {
                return;
            }
        }
        try (Reserve resource = new Reserve()) {
            int t0 = resource.value();
            sum = sum + (t0 + new Reserve().value());
            return sum;
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(InsertionSlots.forHeaderOnly(3) + "," + InsertionSlots.forInit(1) + "," + InsertionSlots.forUpdate(2) + "," + InsertionSlots.tryResources(4));
        return;
    }
}
