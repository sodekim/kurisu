package demo;

public class InvokeSpecial implements demo.Greeter {
    private int total;

    public InvokeSpecial() {
        super();
        return;
    }

    private int add(int amount) {
        this.total += amount;
        return this.total;
    }

    private int addTwice(int first, int second) {
        int t0 = this.add(first);
        return t0 + this.add(second);
    }

    private static InvokeSpecial fresh() {
        return new InvokeSpecial();
    }

    static int throughOther(InvokeSpecial first, InvokeSpecial second) {
        int t0 = first.add(2);
        int t1 = t0 + second.add(3);
        return t1 + first.addTwice(4, 5);
    }

    public String prefix() {
        return demo.Greeter.super.prefix() + this.total;
    }

    public String toString() {
        return super.toString() + "#" + this.total;
    }

    public static void main(String[] args) {
        String t3;
        InvokeSpecial first = InvokeSpecial.fresh();
        InvokeSpecial second = InvokeSpecial.fresh();
        java.io.PrintStream t0 = System.out;
        t0.print(InvokeSpecial.throughOther(first, second));
        System.out.print(" ");
        java.io.PrintStream t1 = System.out;
        t1.print(first.prefix());
        System.out.print(" ");
        java.io.PrintStream t2 = System.out;
        t3 = !first.toString().startsWith("demo.InvokeSpecial@") ? "bad" : "ok";
        t2.print(t3);
        return;
    }
}
