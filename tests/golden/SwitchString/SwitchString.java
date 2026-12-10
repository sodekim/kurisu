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
        String v0 = s;
        int v1 = -1;
        int t0 = v1;
        t9 = t0;
        switch (v0.hashCode()) {
            case 0:
                int t1 = v1;
                t9 = t1;
                if (!!v0.equals("")) {
                    int v2 = 0;
                    int t2 = v2;
                    t9 = t2;
                }
                break;
            case 3105:
                int t3 = v1;
                t9 = t3;
                if (!!v0.equals("ab")) {
                    int v3 = 1;
                    int t4 = v3;
                    t9 = t4;
                }
                break;
            case 96354:
                int t5 = v1;
                t9 = t5;
                if (!!v0.equals("abc")) {
                    int v4 = 2;
                    int t6 = v4;
                    t9 = t6;
                }
                break;
            case 2987074:
                int t7 = v1;
                t9 = t7;
                if (!!v0.equals("abcd")) {
                    int v5 = 3;
                    int t8 = v5;
                    t9 = t8;
                }
                break;
        }
        int v6 = t9;
        int t10 = n;
        t14 = t10;
        switch (v6) {
            case 0:
                int n_2 = 0;
                int t11 = n_2;
                t17 = t11;
                break;
            case 1:
                int n_3 = 2;
                int t12 = n_3;
                t17 = t12;
                break;
            case 2:
                int n_4 = 3;
                int t13 = n_4;
                t14 = t13;
            case 3:
                int n_5 = t14;
                int n_6 = n_5 + 4;
                int t15 = n_6;
                t17 = t15;
                break;
            default:
                int n_7 = -1;
                int t16 = n_7;
                t17 = t16;
        }
        int n_8 = t17;
        return n_8;
    }

    static String pick(String s) {
        int t5;
        String t9;
        String out = "none";
        String v0 = s;
        int v1 = -1;
        int t0 = v1;
        t5 = t0;
        switch (v0.hashCode()) {
            case 120:
                int t1 = v1;
                t5 = t1;
                if (!!v0.equals("x")) {
                    int v2 = 0;
                    int t2 = v2;
                    t5 = t2;
                }
                break;
            case 121:
                int t3 = v1;
                t5 = t3;
                if (!!v0.equals("y")) {
                    int v3 = 1;
                    int t4 = v3;
                    t5 = t4;
                }
                break;
        }
        int v4 = t5;
        String t6 = out;
        t9 = t6;
        switch (v4) {
            case 0:
                String out_2 = "ex";
                String t7 = out_2;
                t9 = t7;
                break;
            case 1:
                String out_3 = "why";
                String t8 = out_3;
                t9 = t8;
                break;
        }
        String out_4 = t9;
        return out_4;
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
