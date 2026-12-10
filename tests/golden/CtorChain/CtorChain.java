package demo;

public class CtorChain extends demo.CtorChainBase {
    int shared = 5;

    String name = "seed";

    int value;

    public CtorChain() {
        super(1);
        this.value = 10;
        return;
    }

    public CtorChain(int x) {
        this();
        this.value = x;
        return;
    }

    public CtorChain(int x, String tag) {
        super(x + 2);
        this.name = tag;
        this.value = -x;
        return;
    }

    int total() {
        int t0 = this.base + this.shared + this.value;
        return t0 + this.name.length();
    }

    public static void main(String[] args) {
        CtorChain first = new CtorChain();
        System.out.println(first.base);
        System.out.println(first.shared);
        System.out.println(first.name);
        System.out.println(first.value);
        java.io.PrintStream t0 = System.out;
        t0.println(first.total());
        CtorChain second = new CtorChain(3);
        System.out.println(second.base);
        System.out.println(second.value);
        java.io.PrintStream t1 = System.out;
        t1.println(second.total());
        CtorChain third = new CtorChain(4, "tag");
        System.out.println(third.base);
        System.out.println(third.name);
        System.out.println(third.value);
        java.io.PrintStream t2 = System.out;
        t2.println(third.total());
        return;
    }
}
