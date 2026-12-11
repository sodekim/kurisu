package demo;

public class NestedLabeled {
    public NestedLabeled() {
        super();
        return;
    }

    static int nested(int n) {
        int sum = 0;
        int i = 0;
        L0: while (!(i >= n)) {
            int j = 0;
            while (!(j >= n)) {
                i++;
                if (j != 2) {
                    if (i < 8) {
                        sum += i * 10 + j;
                        j++;
                        continue;
                    } else {
                        break L0;
                    }
                } else {
                    continue L0;
                }
            }
        }
        return sum;
    }

    static int labeledBlock(int n) {
        int t2;
        int sum = 0;
        if (n <= 0) {
            sum = 1;
            int t1 = sum;
            t2 = t1;
        } else {
            int t0 = sum;
            t2 = t0;
        }
        sum = t2;
        return sum;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(NestedLabeled.nested(5) + " " + NestedLabeled.nested(3) + " " + NestedLabeled.labeledBlock(0) + " " + NestedLabeled.labeledBlock(1));
        return;
    }
}
