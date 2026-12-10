package demo;

public class SwitchString {
    static int code(String s) {
        switch (s) {
            case "alpha":
                return 1;
            case "beta":
                return 2;
            case "gamma":
                return 3;
            default:
                return 0;
        }
    }

    static int nameLength(String s) {
        int n = 0;
        switch (s) {
            case "":
                n = 0;
                break;
            case "ab":
                n = 2;
                break;
            case "abc":
                n = 3;
                // falls through
            case "abcd":
                n += 4;
                break;
            default:
                n = -1;
        }
        return n;
    }

    static String pick(String s) {
        String out = "none";
        switch (s) {
            case "x":
                out = "ex";
                break;
            case "y":
                out = "why";
                break;
        }
        return out;
    }

    public static void main(String[] args) {
        System.out.println(code("alpha") + " " + code("beta") + " "
                + code("gamma") + " " + code("delta"));
        System.out.println(nameLength("") + " " + nameLength("ab") + " "
                + nameLength("abc") + " " + nameLength("abcd") + " "
                + nameLength("zz"));
        System.out.println(pick("x") + " " + pick("y") + " " + pick("z"));
    }
}
