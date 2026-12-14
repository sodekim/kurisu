package demo;

/**
 * ADR 0021 §4: an anonymous class in a promoted enum's `static {}` is not a
 * constant body (its supertype is Runnable, not the enum). It continues through
 * the ADR 0015 ladder and, having no host method to inline into, is written as
 * a same-package top-level class.
 */
public enum EnumBodyStaticAnon {
    A {
        @Override
        int value() {
            return 1;
        }
    },
    B;

    int value() {
        return 0;
    }

    static final Runnable TASK;

    static {
        TASK = new Runnable() {
            @Override
            public void run() {
                System.out.println("task");
            }
        };
    }

    public static void main(String[] args) {
        TASK.run();
        System.out.println(A.value() + B.value());
    }
}
