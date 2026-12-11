package lambda;

class LambdaHost {
    static int run(final int a) {
        Runnable r = () -> {
            class L {
                int v() {
                    return a;
                }
            }
            System.out.println(new L().v());
        };
        r.run();
        return a;
    }
}
