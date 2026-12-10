package demo;

public class FallbackDispatcher {
    public FallbackDispatcher() {
        super();
        return;
    }

    static int walk(int x) {
        int result = 0;
        int t0 = 0;
        while (true) {
            switch (t0) {
                case 0:
                    result = 0;
                    t0 = 1;
                    continue;
                case 1:
                    if (x <= 0) {
                        t0 = 10;
                        continue;
                    } else {
                        t0 = 2;
                        continue;
                    }
                case 2:
                    switch (x) {
                        case 1:
                            t0 = 3;
                            continue;
                        case 2:
                            t0 = 6;
                            continue;
                        case 3:
                            t0 = 7;
                            continue;
                        default:
                            t0 = 8;
                            continue;
                    }
                case 3:
                    if (result <= 0) {
                        t0 = 5;
                        continue;
                    } else {
                        t0 = 4;
                        continue;
                    }
                case 4:
                    return 1;
                case 5:
                    result++;
                    t0 = 9;
                    continue;
                case 6:
                    result += 2;
                    t0 = 7;
                    continue;
                case 7:
                    x += -1;
                    t0 = 1;
                    continue;
                case 8:
                    result += -1;
                    t0 = 9;
                    continue;
                case 9:
                    x += -1;
                    t0 = 1;
                    continue;
                case 10:
                    return result;
            }
        }
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(FallbackDispatcher.walk(6));
        return;
    }
}
