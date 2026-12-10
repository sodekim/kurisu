package demo;

public enum Enum {
    RED,
    GREEN;

    int weight = 3;

    private Enum() {
        return;
    }

    int weight() {
        int t0 = this.weight;
        return t0 + this.ordinal();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(Enum.values().length);
        java.io.PrintStream t1 = System.out;
        t1.println(Enum.valueOf("RED").name());
        java.io.PrintStream t2 = System.out;
        t2.println(Enum.GREEN.ordinal());
        java.io.PrintStream t3 = System.out;
        t3.println(Enum.RED.weight());
        System.out.println(Enum.RED.weight);
        java.io.PrintStream t4 = System.out;
        t4.println(Enum.values()[1].weight());
        return;
    }
}
