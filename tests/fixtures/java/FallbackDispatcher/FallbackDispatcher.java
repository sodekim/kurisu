package demo;

public class FallbackDispatcher {
    static int walk(int x) {
        int result = 0;
        while (x > 0) {
            switch (x) {
                case 1:
                    if (result > 0) {
                        return 1;
                    }
                    result++;
                    break;
                case 2:
                    result += 2;
                    // fall through
                case 3:
                    x--;
                    continue;
                default:
                    result--;
                    break;
            }
            x--;
        }
        return result;
    }

    public static void main(String[] args) {
        System.out.println(walk(6));
    }
}
