package demo;

public class FoldAnon {
    int base = 1;

    public FoldAnon() {
        super();
        return;
    }

    Runnable make(int q) {
        demo.FoldAnon.Val v = new demo.FoldAnon.Val() {
                @Override
                public int value() {
                    return q + FoldAnon.this.base;
                }
            };
        return new Runnable() {
                public void run() {
                    java.io.PrintStream t0 = System.out;
                    StringBuilder t1 = new StringBuilder().append("A");
                    t0.println(t1.append(v.value()).toString());
                    return;
                }
            };
    }

    public static void main(String[] args) {
        new FoldAnon().make(6).run();
        return;
    }

    static interface Val {
        public abstract int value();
    }
}
