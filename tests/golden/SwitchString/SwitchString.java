package demo;

public class SwitchString {
    public SwitchString() {
        super();
        return;
    }

    static int code(String s) {
        String v0 = s;
        switch (v0) {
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
        int t4;
        int t7;
        int n = 0;
        String v1 = s;
        int t0 = n;
        t4 = t0;
        switch (v1) {
            case "":
                n = 0;
                int t1 = n;
                t7 = t1;
                break;
            case "ab":
                n = 2;
                int t2 = n;
                t7 = t2;
                break;
            case "abc":
                n = 3;
                int t3 = n;
                t4 = t3;
            case "abcd":
                n = t4;
                n += 4;
                int t5 = n;
                t7 = t5;
                break;
            default:
                n = -1;
                int t6 = n;
                t7 = t6;
        }
        n = t7;
        return n;
    }

    static String pick(String s) {
        String t3;
        String out = "none";
        String v1 = s;
        String t0 = out;
        t3 = t0;
        switch (v1) {
            case "x":
                out = "ex";
                String t1 = out;
                t3 = t1;
                break;
            case "y":
                out = "why";
                String t2 = out;
                t3 = t2;
                break;
        }
        out = t3;
        return out;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(SwitchString.code("alpha") + " " + SwitchString.code("beta") + " " + SwitchString.code("gamma") + " " + SwitchString.code("delta"));
        java.io.PrintStream t5 = System.out;
        t5.println(SwitchString.nameLength("") + " " + SwitchString.nameLength("ab") + " " + SwitchString.nameLength("abc") + " " + SwitchString.nameLength("abcd") + " " + SwitchString.nameLength("zz"));
        java.io.PrintStream t11 = System.out;
        t11.println(SwitchString.pick("x") + " " + SwitchString.pick("y") + " " + SwitchString.pick("z"));
        return;
    }
}
