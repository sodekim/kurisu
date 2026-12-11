package demo;

public class MemberInner {
    int seed;
    static int calls;

    class Inner extends MemberInnerRunner {
        int total;

        Inner() {
            this(1);
        }

        Inner(int value) {
            seed = value;
            calls = calls + 1;
            total = seed + value;
        }

        int add(int k) {
            seed = seed + k;
            return seed + total;
        }

        int callCount() {
            return calls;
        }

        MemberInner outer() {
            return MemberInner.this;
        }
    }
}

class MemberInnerRunner {
    public static void main(String[] args) {
        MemberInner outer = new MemberInner();
        MemberInner.Inner inner = outer.new Inner(10);
        System.out.println(inner.add(2));
        System.out.println(inner.total);
        System.out.println(inner.callCount());
        System.out.println(inner.outer() == outer);
        MemberInner.Inner other = outer.new Inner();
        System.out.println(other.total);
    }
}
