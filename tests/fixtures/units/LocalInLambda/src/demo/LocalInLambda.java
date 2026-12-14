package demo;

public class LocalInLambda {
    int base = 10;

    Runnable make(final int q) {
        return () -> {
            class InLambda {
                int value() {
                    return q + base;
                }
            }
            System.out.println("I" + new InLambda().value());
        };
    }

    public static void main(String[] args) {
        new LocalInLambda().make(5).run();
    }
}
