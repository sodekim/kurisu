package demo;

public class SwitchString {
    public SwitchString() {
        super();
        return;
    }

    static int code(String s) {
        int t7;
        String v0 = s;
        int v1 = -1;
        int t0 = v1;
        t7 = t0;
        switch (v0.hashCode()) {
            case 92909918:
                int t1 = v1;
                t7 = t1;
                if (!!v0.equals("alpha")) {
                    int v2 = 0;
                    int t2 = v2;
                    t7 = t2;
                }
                break;
            case 3020272:
                int t3 = v1;
                t7 = t3;
                if (!!v0.equals("beta")) {
                    int v3 = 1;
                    int t4 = v3;
                    t7 = t4;
                }
                break;
            case 98120615:
                int t5 = v1;
                t7 = t5;
                if (!!v0.equals("gamma")) {
                    int v4 = 2;
                    int t6 = v4;
                    t7 = t6;
                }
                break;
        }
        int v5 = t7;
        switch (v5) {
            case 0:
                return 1;
            case 1:
                return 2;
            case 2:
                return 3;
            default:
                return 0;
        }
    }

    static int nameLength(String s) {
        int t9;
        int t14;
        int t17;
        int n = 0;
        String v1 = s;
        int v2 = -1;
        int t0 = v2;
        t9 = t0;
        switch (v1.hashCode()) {
            case 0:
                int t1 = v2;
                t9 = t1;
                if (!!v1.equals("")) {
                    int v3 = 0;
                    int t2 = v3;
                    t9 = t2;
                }
                break;
            case 3105:
                int t3 = v2;
                t9 = t3;
                if (!!v1.equals("ab")) {
                    int v4 = 1;
                    int t4 = v4;
                    t9 = t4;
                }
                break;
            case 96354:
                int t5 = v2;
                t9 = t5;
                if (!!v1.equals("abc")) {
                    int v5 = 2;
                    int t6 = v5;
                    t9 = t6;
                }
                break;
            case 2987074:
                int t7 = v2;
                t9 = t7;
                if (!!v1.equals("abcd")) {
                    int v6 = 3;
                    int t8 = v6;
                    t9 = t8;
                }
                break;
        }
        int v7 = t9;
        int t10 = n;
        t14 = t10;
        switch (v7) {
            case 0:
                n = 0;
                int t11 = n;
                t17 = t11;
                break;
            case 1:
                n = 2;
                int t12 = n;
                t17 = t12;
                break;
            case 2:
                n = 3;
                int t13 = n;
                t14 = t13;
            case 3:
                n = t14;
                n = n + 4;
                int t15 = n;
                t17 = t15;
                break;
            default:
                n = -1;
                int t16 = n;
                t17 = t16;
        }
        n = t17;
        return n;
    }

    static String pick(String s) {
        int t5;
        String t9;
        String out = "none";
        String v1 = s;
        int v2 = -1;
        int t0 = v2;
        t5 = t0;
        switch (v1.hashCode()) {
            case 120:
                int t1 = v2;
                t5 = t1;
                if (!!v1.equals("x")) {
                    int v3 = 0;
                    int t2 = v3;
                    t5 = t2;
                }
                break;
            case 121:
                int t3 = v2;
                t5 = t3;
                if (!!v1.equals("y")) {
                    int v4 = 1;
                    int t4 = v4;
                    t5 = t4;
                }
                break;
        }
        int v5 = t5;
        String t6 = out;
        t9 = t6;
        switch (v5) {
            case 0:
                out = "ex";
                String t7 = out;
                t9 = t7;
                break;
            case 1:
                out = "why";
                String t8 = out;
                t9 = t8;
                break;
        }
        out = t9;
        return out;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder();
        StringBuilder t2 = t1.append(SwitchString.code("alpha")).append(" ");
        StringBuilder t3 = t2.append(SwitchString.code("beta")).append(" ");
        StringBuilder t4 = t3.append(SwitchString.code("gamma")).append(" ");
        t0.println(t4.append(SwitchString.code("delta")).toString());
        java.io.PrintStream t5 = System.out;
        StringBuilder t6 = new StringBuilder();
        StringBuilder t7 = t6.append(SwitchString.nameLength("")).append(" ");
        StringBuilder t8 = t7.append(SwitchString.nameLength("ab")).append(" ");
        StringBuilder t9 = t8.append(SwitchString.nameLength("abc")).append(" ");
        StringBuilder t10 = t9.append(SwitchString.nameLength("abcd")).append(" ");
        t5.println(t10.append(SwitchString.nameLength("zz")).toString());
        java.io.PrintStream t11 = System.out;
        StringBuilder t12 = new StringBuilder();
        StringBuilder t13 = t12.append(SwitchString.pick("x")).append(" ");
        StringBuilder t14 = t13.append(SwitchString.pick("y")).append(" ");
        t11.println(t14.append(SwitchString.pick("z")).toString());
        return;
    }
}
