package demo;

public class CtorChain extends CtorChainBase {
    int shared = 5;
    String name = "seed";
    int value;

    public CtorChain() {
        super(1);
        value = 10;
    }

    public CtorChain(int x) {
        this();
        value = x;
    }

    public CtorChain(int x, String tag) {
        super(x + 2);
        this.name = tag;
        value = -x;
    }

    int total() {
        return base + shared + value + name.length();
    }

    public static void main(String[] args) {
        CtorChain first = new CtorChain();
        System.out.println(first.base);
        System.out.println(first.shared);
        System.out.println(first.name);
        System.out.println(first.value);
        System.out.println(first.total());
        CtorChain second = new CtorChain(3);
        System.out.println(second.base);
        System.out.println(second.value);
        System.out.println(second.total());
        CtorChain third = new CtorChain(4, "tag");
        System.out.println(third.base);
        System.out.println(third.name);
        System.out.println(third.value);
        System.out.println(third.total());
    }
}

class CtorChainBase {
    int base;

    CtorChainBase(int base) {
        this.base = base;
    }
}
