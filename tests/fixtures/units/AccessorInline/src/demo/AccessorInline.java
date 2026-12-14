package demo;

public class AccessorInline {
    private int count = 1;
    private String label = "a";
    private static String tag = "t";
    private static int total = 0;

    private int bump() {
        count = count + 1;
        return count;
    }

    private static int addStatic(int x) {
        total = total + x;
        return total;
    }

    int run() {
        Inner inner = new Inner();
        inner.write(5);
        inner.increment();
        inner.retag("b");
        Staff staff = new Staff();
        staff.writeStatic(3);
        int result = inner.read() + staff.readStatic() + inner.callBump() + staff.callStatic(2);
        result = result + inner.tag().length() + label.length();
        return result;
    }

    class Inner {
        int read() {
            return count;
        }

        void write(int value) {
            count = value;
        }

        void increment() {
            count += 1;
        }

        String tag() {
            return tag;
        }

        void retag(String value) {
            tag = value;
        }

        int callBump() {
            return bump();
        }
    }

    static class Staff {
        int readStatic() {
            return total;
        }

        void writeStatic(int value) {
            total = value;
        }

        int callStatic(int x) {
            return addStatic(x);
        }
    }

    public static void main(String[] args) {
        System.out.println("I" + new AccessorInline().run());
    }
}
