package edge;

public class Switches {
    public static int dense(int x) {
        switch (x) {
            case 0: return 10;
            case 1: return 11;
            case 2: return 12;
            case 3: return 13;
            default: return -1;
        }
    }

    public static int sparse(int x) {
        switch (x) {
            case -1000: return 1;
            case 7: return 2;
            case 40000: return 3;
            default: return 0;
        }
    }

    public static int fallthrough(int x) {
        int r = 0;
        switch (x) {
            case 1:
                r += 1;
            case 2:
                r += 2;
                break;
            case 3:
                r += 3;
            default:
                r += 4;
        }
        return r;
    }

    public static int string(String s) {
        switch (s) {
            case "a": return 1;
            case "bb": return 2;
            case "ccc": return 3;
            default: return 0;
        }
    }

    public static int nested(int a, int b) {
        switch (a) {
            case 0:
                switch (b) {
                    case 5: return 50;
                    default: return 51;
                }
            case 1: return 10;
            default: return 99;
        }
    }
}
