package demo;

public class InsertionLca {
    public InsertionLca() {
        super();
        return;
    }

    static int pick(int k) {
        class Probe {
            Probe() {
                super();
                return;
            }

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

    static int guard(int k) {
        class Guard {
            Guard() {
                super();
                return;
            }

            int value() {
                return k + 1;
            }
        }
        try {
            if (k >= 0) {
                int t0 = new Guard().value();
                return t0;
            } else {
                throw new IllegalStateException("negative");
            }
        } catch (IllegalStateException error) {
            return new Guard().value() + 1000;
        }
    }

    static int branch(int k) {
        int t2;
        int out = 0;
        int t0 = out;
        t2 = t0;
        if (!(k <= 0)) {
            class InBranch {
                InBranch() {
                    super();
                    return;
                }

                int value() {
                    return k + 4;
                }
            }
            out = new InBranch().value();
            int t1 = out;
            t2 = t1;
        }
        out = t2;
        return out;
    }

    static int loop(int k) {
        int sum = 0;
        for (int i = 0; !(i >= k); i++) {
            class InLoop {
                InLoop() {
                    super();
                    return;
                }

                int value() {
                    return k * 3;
                }
            }
            sum += new InLoop().value();
        }
        return sum;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("L");
        StringBuilder t2 = t1.append(InsertionLca.pick(0)).append(",");
        StringBuilder t3 = t2.append(InsertionLca.pick(1)).append(",");
        StringBuilder t4 = t3.append(InsertionLca.pick(2)).append(",");
        StringBuilder t5 = t4.append(InsertionLca.guard(-1)).append(",");
        StringBuilder t6 = t5.append(InsertionLca.branch(2)).append(",");
        StringBuilder t7 = t6.append(InsertionLca.branch(-2)).append(",");
        t0.println(t7.append(InsertionLca.loop(3)).toString());
        return;
    }
}
