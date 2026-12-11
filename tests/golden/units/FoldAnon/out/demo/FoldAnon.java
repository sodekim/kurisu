package demo;

public class FoldAnon {
    int base = 1;

    public FoldAnon() {
        super();
        return;
    }

    Runnable make(int q) {
        demo.FoldAnon.Val v = (demo.FoldAnon.Val) new demo.FoldAnon.Val() {
                public int value() {
                    return q + FoldAnon.this.base;
                }
            };
        return (Runnable) new Runnable() {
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
