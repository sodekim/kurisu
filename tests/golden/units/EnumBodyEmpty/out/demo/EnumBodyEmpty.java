package demo;

public enum EnumBodyEmpty {
    A {},
    B;

    private EnumBodyEmpty() {
        return;
    }

    int rank() {
        return 1;
    }

    public static void main(String[] args) {
        boolean t4;
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyEmpty.A.rank());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyEmpty.B.rank());
        java.io.PrintStream t2 = System.out;
        Class t3 = EnumBodyEmpty.A.getClass();
        t4 = t3 == EnumBodyEmpty.B.getClass();
        t2.println(t4);
        java.io.PrintStream t5 = System.out;
        t5.println(EnumBodyEmpty.A.getClass().getName().startsWith("demo.EnumBodyEmpty"));
        return;
    }
}
