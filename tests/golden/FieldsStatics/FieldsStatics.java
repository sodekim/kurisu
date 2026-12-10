package demo;

public class FieldsStatics {
    static int counter;

    static final int MAX = 99;

    static final long BIG = 1234L;

    static final String TAG = "field";

    static final char LETTER = 70;

    static final double PI = 3.5;

    static final int COMPUTED;

    static final boolean ENABLED = true;

    static int seeded;

    static int other;

    int value;

    String label;

    static {
        COMPUTED = FieldsStatics.compute();
        FieldsStatics.seeded = FieldsStatics.seed();
        FieldsStatics.other = 11;
    }

    public FieldsStatics() {
        super();
        return;
    }

    static int seed() {
        FieldsStatics.counter = 1;
        return 42;
    }

    static int compute() {
        return 56;
    }

    static int readCounter() {
        return FieldsStatics.counter;
    }

    static void writeCounter(int n) {
        FieldsStatics.counter = n;
        return;
    }

    static void bump() {
        FieldsStatics.counter = FieldsStatics.counter + 1;
        return;
    }

    void setValue(int n) {
        this.value = n;
        return;
    }

    int getValue() {
        return this.value;
    }

    int addBase() {
        return this.value + 99;
    }

    public static void main(String[] args) {
        System.out.println(FieldsStatics.counter);
        System.out.println(FieldsStatics.seeded);
        System.out.println(FieldsStatics.other);
        System.out.println(FieldsStatics.COMPUTED);
        FieldsStatics.bump();
        System.out.println(FieldsStatics.counter);
        FieldsStatics.writeCounter(5);
        java.io.PrintStream t0 = System.out;
        t0.println(FieldsStatics.readCounter());
        System.out.println(99);
        System.out.println(1234L);
        System.out.println("field");
        System.out.println(70);
        System.out.println(3.5);
        FieldsStatics obj = new FieldsStatics();
        obj.setValue(9);
        java.io.PrintStream t1 = System.out;
        t1.println(obj.getValue());
        java.io.PrintStream t2 = System.out;
        t2.println(obj.addBase());
        obj.label = "tag";
        System.out.println(obj.label);
        return;
    }
}
