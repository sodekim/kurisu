package demo;

public class FallbackDuplication {
    public FallbackDuplication() {
        super();
        return;
    }

    static int scan(int n) {
        int result = 0;
        int i = 0;
        if (!(i >= n)) {
            do {
                switch (i) {
                    case 0:
                        result++;
                        break;
                    case 1:
                        result += 2;
                        result++;
                        break;
                    default:
                        result += -1;
                        result++;
                }
                i++;
            } while (!(i >= n));
        }
        return result;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(FallbackDuplication.scan(5));
        return;
    }
}
