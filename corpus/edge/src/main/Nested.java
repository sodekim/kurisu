package edge;

public class Nested {
    private final int base = 5;

    public class Inner {
        private final int delta;

        public Inner(int delta) {
            this.delta = delta;
        }

        public int total() {
            return base + delta;
        }
    }

    public int use(int delta) {
        Inner inner = new Inner(delta);
        return inner.total();
    }
}
