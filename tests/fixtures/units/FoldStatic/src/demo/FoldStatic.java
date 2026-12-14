package demo;

/**
 * B1: a local class and an anonymous class inside a `static` method. The host
 * method has no `this`, so the capture arguments are ordinary parameters
 * (constructor parameter plus field), never `X.this`.
 */
public class FoldStatic {
    static int base = 5;

    static int run(final int a) {
        class Local {
            int value() {
                return a + base;
            }
        }
        Runnable probe = new Runnable() {
            @Override
            public void run() {
                System.out.println("static " + (a + base));
            }
        };
        probe.run();
        return new Local().value();
    }

    public static void main(String[] args) {
        System.out.println("S" + run(7));
    }
}
