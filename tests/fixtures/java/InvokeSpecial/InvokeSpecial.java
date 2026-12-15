package demo;

interface Greeter {
    default String prefix() {
        return "v=";
    }
}

public class InvokeSpecial implements Greeter {
    private int total;

    private int add(int amount) {
        this.total += amount;
        return this.total;
    }

    private int addTwice(int first, int second) {
        return add(first) + add(second);
    }

    private static InvokeSpecial fresh() {
        return new InvokeSpecial();
    }

    static int throughOther(InvokeSpecial first, InvokeSpecial second) {
        return first.add(2) + second.add(3) + first.addTwice(4, 5);
    }

    @Override
    public String prefix() {
        return Greeter.super.prefix() + this.total;
    }

    @Override
    public String toString() {
        return super.toString() + "#" + this.total;
    }

    public static void main(String[] args) {
        InvokeSpecial first = fresh();
        InvokeSpecial second = fresh();
        System.out.print(throughOther(first, second));
        System.out.print(" ");
        System.out.print(first.prefix());
        System.out.print(" ");
        System.out.print(first.toString().startsWith("demo.InvokeSpecial@") ? "ok" : "bad");
    }
}
