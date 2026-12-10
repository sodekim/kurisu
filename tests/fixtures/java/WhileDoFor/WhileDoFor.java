package demo;

public class WhileDoFor {
    static int whileSum(int n) {
        int sum = 0;
        int i = 0;
        while (i < n) {
            sum += i;
            i++;
        }
        return sum + i;
    }

    static int doCountdown(int n) {
        int sum = 0;
        do {
            sum += n;
            n--;
        } while (n > 0);
        return sum;
    }

    static int forSum(int n) {
        int sum = 0;
        for (int i = 1; i <= n; i++) {
            sum += i;
        }
        return sum;
    }

    static int breakContinue(int n) {
        int sum = 0;
        for (int i = 0; i < n; i++) {
            if (i == 2) {
                continue;
            }
            if (i == 6) {
                break;
            }
            sum += i;
        }
        return sum;
    }

    static int infinite(int n) {
        int i = 0;
        while (true) {
            if (i >= n) {
                break;
            }
            i++;
        }
        return i;
    }

    public static void main(String[] args) {
        System.out.println(whileSum(5) + " " + doCountdown(5) + " "
                + forSum(5) + " " + breakContinue(10) + " " + infinite(4));
    }
}
