package demo;

public class IfElse {
    static int sign(int n) {
        if (n > 0) {
            return 1;
        }
        if (n < 0) {
            return -1;
        }
        return 0;
    }

    static int classify(int n) {
        int r;
        if (n >= 10) {
            r = 2;
        } else {
            r = 1;
        }
        return r;
    }

    static int clamp(int n) {
        int r = n;
        if (r > 100) {
            r = 100;
        }
        return r;
    }

    public static void main(String[] args) {
        System.out.println(sign(5));
        System.out.println(sign(-5));
        System.out.println(sign(0));
        System.out.println(classify(10) + " " + classify(9));
        System.out.println(clamp(200) + " " + clamp(50));
    }
}
