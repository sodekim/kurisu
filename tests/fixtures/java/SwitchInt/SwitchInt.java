package demo;

public class SwitchInt {
    static int dense(int x) {
        int r = 0;
        switch (x) {
            case 0:
                r = 10;
                break;
            case 1:
                r = 11;
                // falls through
            case 2:
                r += 2;
                break;
            default:
                r = -1;
        }
        return r;
    }

    static int shared(int x) {
        switch (x) {
            case 0:
            case 1:
                return 5;
            case 2:
                break;
            case 3:
                return 7;
            default:
                return 9;
        }
        return 8;
    }

    static String sparse(int x) {
        switch (x) {
            case 1:
                return "one";
            case 100:
                return "hundred";
            case -7:
                return "minus seven";
            default:
                return "other";
        }
    }

    static int middleDefault(int x) {
        switch (x) {
            case 0:
                return 0;
            default:
                return -1;
            case 2:
                return 2;
        }
    }

    static int noDefault(int x) {
        int r = 0;
        switch (x) {
            case 1:
                r = 1;
                break;
            case 2:
                r = 2;
        }
        return r;
    }

    static int emptyCase(int x) {
        int r = 0;
        switch (x) {
            case 0:
                break;
            case 1:
                r = 1;
                break;
            case 2:
                break;
        }
        return r + 2;
    }

    static int defaultChain(int x) {
        int r = 0;
        switch (x) {
            case 0:
                r = 1;
            default:
                r += 5;
                break;
            case 3:
                r = 9;
        }
        return r;
    }

    static int defaultShared(int x) {
        switch (x) {
            case 0:
                return 1;
            default:
            case 5:
                return 2;
        }
    }

    static int partial(int x) {
        int r;
        switch (x) {
            case 0:
                r = 1;
                break;
            case 1:
                r = 2;
                break;
            default:
                return -1;
        }
        return r * 10;
    }

    public static void main(String[] args) {
        System.out.println(dense(0) + " " + dense(1) + " " + dense(2) + " "
                + dense(3));
        System.out.println(shared(0) + " " + shared(1) + " " + shared(2) + " "
                + shared(3) + " " + shared(4));
        System.out.println(sparse(1) + " " + sparse(100) + " " + sparse(-7) + " "
                + sparse(5));
        System.out.println(middleDefault(0) + " " + middleDefault(2) + " "
                + middleDefault(-3));
        System.out.println(noDefault(1) + " " + noDefault(2) + " "
                + noDefault(3));
        System.out.println(partial(0) + " " + partial(1) + " " + partial(5));
        System.out.println(emptyCase(0) + " " + emptyCase(1) + " "
                + emptyCase(2) + " " + emptyCase(9));
        System.out.println(defaultChain(0) + " " + defaultChain(3) + " "
                + defaultChain(7));
        System.out.println(defaultShared(0) + " " + defaultShared(5) + " "
                + defaultShared(7));
    }
}
