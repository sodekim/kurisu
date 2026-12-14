package demo;

class Other {
    int base = 10;

    class Inner {
        final int x;

        Inner(int x) {
            this.x = x;
        }

        int value() {
            return x + base;
        }
    }
}
