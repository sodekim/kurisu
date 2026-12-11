package edge;

public class Loops {
    public static int whileLoop(int n) {
        int i = 0;
        int sum = 0;
        while (i < n) {
            sum += i;
            i++;
        }
        return sum;
    }

    public static int doWhile(int n) {
        int i = 0;
        int sum = 0;
        do {
            sum += i;
            i++;
        } while (i < n);
        return sum;
    }

    public static int forLoop(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            if (i % 2 == 0) {
                continue;
            }
            if (i > 100) {
                break;
            }
            sum += i;
        }
        return sum;
    }

    public static int labeled(int n) {
        int count = 0;
        outer:
        for (int i = 0; i < n; i++) {
            for (int j = 0; j < n; j++) {
                if (i * j > 20) {
                    break outer;
                }
                if (j == 7) {
                    continue outer;
                }
                count++;
            }
        }
        return count;
    }

    public static int nested(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            for (int j = 0; j < n; j++) {
                sum += i + j;
            }
        }
        return sum;
    }
}
