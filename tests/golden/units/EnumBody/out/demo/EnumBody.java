package demo;

public enum EnumBody {
    RED {
        int rank() {
            return 1;
        }
    },
    GREEN {
        int extra = 4;

        String label = new StringBuilder().append("g").append(this.extra).toString();

        int rank() {
            int t0 = this.extra;
            return t0 + this.label.length();
        }
    },
    BLUE;

    private EnumBody() {
        return;
    }

    int rank() {
        return 0;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBody.RED.rank());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBody.GREEN.rank());
        java.io.PrintStream t2 = System.out;
        t2.println(EnumBody.BLUE.rank());
        java.io.PrintStream t3 = System.out;
        t3.println(EnumBody.RED.name());
        java.io.PrintStream t4 = System.out;
        t4.println(EnumBody.values().length);
        java.io.PrintStream t5 = System.out;
        t5.println(EnumBody.RED.getClass().getName().startsWith("demo.EnumBody"));
        return;
    }
}
