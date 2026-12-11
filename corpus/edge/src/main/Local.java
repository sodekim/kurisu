package edge;

public class Local {
    public int use(final int seed) {
        class Helper {
            private final int value;

            Helper(int value) {
                this.value = value;
            }

            int result() {
                return value + seed;
            }
        }
        Helper helper = new Helper(seed * 2);
        return helper.result();
    }

    public String name() {
        return "local";
    }
}
