package demo;

public class FoldLocal {
    int base = 10;

    int run(final int add) {
        class Local {
            int value() {
                return base + add;
            }
        }
        Local first = new Local();
        Local second = new Local();
        return first.value() + second.value();
    }

    public static void main(String[] args) {
        System.out.println("L" + new FoldLocal().run(3));
    }
}
