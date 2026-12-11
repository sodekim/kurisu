package fixtures;

class CtorAnon {
    static int run(final int n) {
        Base b = new Base(n + 1) {
            {
                Trace.add(n);
            }

            int calc() {
                return value + n;
            }
        };
        return b.calc();
    }
}
