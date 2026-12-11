package fixtures;

class LocalCapture {
    static int run(final int a) {
        class Local {
            int v() {
                return a + 1;
            }
        }
        Local l = new Local();
        int first = l.v();
        return first + new Local().v();
    }
}
