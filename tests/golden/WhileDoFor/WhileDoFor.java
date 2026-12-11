package demo;

public class WhileDoFor {
    public WhileDoFor() {
        super();
        return;
    }

    static int whileSum(int n) {
        int sum = 0;
        int i = 0;
        while (!(i >= n)) {
            sum += i;
            i++;
        }
        return sum + i;
    }

    static int doCountdown(int n) {
        int sum = 0;
        do {
            sum += n;
            n += -1;
        } while (n > 0);
        return sum;
    }

    static int forSum(int n) {
        int sum = 0;
        for (int i = 1; !(i > n); i++) {
            sum += i;
        }
        return sum;
    }

    static int breakContinue(int n) {
        int sum = 0;
        int i = 0;
        while (!(i >= n)) {
            if (i != 2) {
                if (i != 6) {
                    sum += i;
                    i++;
                    continue;
                } else {
                    break;
                }
            } else {
                i++;
                continue;
            }
        }
        return sum;
    }

    static int infinite(int n) {
        int i = 0;
        while (i < n) {
            i++;
        }
        return i;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(WhileDoFor.whileSum(5) + " " + WhileDoFor.doCountdown(5) + " " + WhileDoFor.forSum(5) + " " + WhileDoFor.breakContinue(10) + " " + WhileDoFor.infinite(4));
        return;
    }
}
