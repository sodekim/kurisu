package demo;

public class FoldAnon {
    int base = 1;

    interface Val {
        int value();
    }

    Runnable make(final int q) {
        Val v = new Val() {
            public int value() {
                return q + base;
            }
        };
        return new Runnable() {
            public void run() {
                System.out.println("A" + v.value());
            }
        };
    }

    public static void main(String[] args) {
        new FoldAnon().make(6).run();
    }
}
