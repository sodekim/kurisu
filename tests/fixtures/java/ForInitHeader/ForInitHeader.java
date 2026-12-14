package demo;

public class ForInitHeader {
    static int sameType(int n) {
        int i = 0;
        int j = 0;
        while (i < n) {
            j += i;
            i++;
        }
        return n;
    }

    static int mixedType(int n) {
        long sum = 0;
        int i = 0;
        long k = 2L;
        while (i < n) {
            sum += k;
            i++;
        }
        return (int) sum;
    }

    static int writeAfter(int n) {
        int i = 0;
        while (i < n) {
            i++;
        }
        i = 5;
        return n;
    }

    static int unsure(int n) {
        int i = 0;
        while (i < n) {
            if (i == 3) {
                i++;
            }
            i++;
        }
        return i;
    }

    public static void main(String[] args) {
        System.out.println(sameType(5) + " " + mixedType(5) + " "
                + writeAfter(3) + " " + unsure(9));
    }
}
