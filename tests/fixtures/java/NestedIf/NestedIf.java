package demo;

public class NestedIf {
    static int nested(int a, int b) {
        int r;
        if (a > 0) {
            if (b > 0) {
                r = 1;
            } else {
                r = 2;
            }
        } else if (a == 0) {
            r = 3;
        } else {
            r = 4;
        }
        return r;
    }

    static int localJoin(int a, int b) {
        int r = 0;
        if (a > 0) {
            if (b > 0) {
                r = 10;
            } else {
                r = 20;
            }
        }
        return r;
    }

    static int early(int a) {
        if (a > 0) {
            if (a > 10) {
                return 11;
            }
            return 12;
        }
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(nested(1, 1) + " " + nested(1, 0) + " "
                + nested(0, 5) + " " + nested(-1, 0));
        System.out.println(localJoin(1, 1) + " " + localJoin(1, 0) + " "
                + localJoin(0, 1));
        System.out.println(early(20) + " " + early(5) + " " + early(-1));
    }
}
