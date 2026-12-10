package demo;

public class FieldsStatics {
    static int counter;
    static final int MAX = 99;
    static final long BIG = 1234L;
    static final String TAG = "field";
    static final char LETTER = 'F';
    static final double PI = 3.5;
    static final int COMPUTED = compute();
    static final boolean ENABLED = true;
    static int seeded = seed();
    static int other = 11;
    int value;
    String label;

    static int seed() {
        counter = 1;
        return 40 + 2;
    }

    static int compute() {
        return 7 * 8;
    }

    static int readCounter() {
        return counter;
    }

    static void writeCounter(int n) {
        counter = n;
    }

    static void bump() {
        counter = counter + 1;
    }

    void setValue(int n) {
        this.value = n;
    }

    int getValue() {
        return this.value;
    }

    int addBase() {
        return this.value + MAX;
    }

    public static void main(String[] args) {
        System.out.println(counter);
        System.out.println(seeded);
        System.out.println(other);
        System.out.println(COMPUTED);
        bump();
        System.out.println(counter);
        writeCounter(5);
        System.out.println(readCounter());
        System.out.println(MAX);
        System.out.println(BIG);
        System.out.println(TAG);
        System.out.println((int) LETTER);
        System.out.println(PI);
        FieldsStatics obj = new FieldsStatics();
        obj.setValue(9);
        System.out.println(obj.getValue());
        System.out.println(obj.addBase());
        obj.label = "tag";
        System.out.println(obj.label);
    }
}
