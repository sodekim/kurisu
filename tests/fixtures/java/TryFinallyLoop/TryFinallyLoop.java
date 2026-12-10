package demo;

public class TryFinallyLoop {
    static int loop(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            try {
                if (i == 3) {
                    continue;
                }
                if (i == 5) {
                    break;
                }
                sum += i;
            } finally {
                sum++;
            }
        }
        return sum;
    }

    public static void main(String[] args) {
        System.out.println(loop(10));
    }
}
