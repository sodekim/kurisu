package demo;

public class FallbackDuplication {
    static int scan(int n) {
        int result = 0;
        for (int i = 0; i < n; i++) {
            switch (i) {
                case 0:
                    result++;
                    continue;
                case 1:
                    result += 2;
                    break;
                default:
                    result--;
                    break;
            }
            result++;
        }
        return result;
    }

    public static void main(String[] args) {
        System.out.println(scan(5));
    }
}
