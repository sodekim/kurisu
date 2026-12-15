package demo;

public class ForInitHeader {
    public ForInitHeader() {
        super();
        return;
    }

    static int sameType(int n) {
        for (int i = 0, j = 0; !(i >= n); i++) {
            j += i;
        }
        return n;
    }

    static int mixedType(int n) {
        long sum = 0L;
        int i = 0;
        for (long k = 2L; !(i >= n); i++) {
            sum += k;
        }
        return (int) sum;
    }

    static int writeAfter(int n) {
        int i = 0;
        while (!(i >= n)) {
            i++;
        }
        i = 5;
        return n;
    }

    static int unsure(int n) {
        int i = 0;
        while (!(i >= n)) {
            if (!(i != 3)) {
                i++;
            }
            i++;
        }
        return i;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(ForInitHeader.sameType(5) + " " + ForInitHeader.mixedType(5) + " " + ForInitHeader.writeAfter(3) + " " + ForInitHeader.unsure(9));
        return;
    }
}
