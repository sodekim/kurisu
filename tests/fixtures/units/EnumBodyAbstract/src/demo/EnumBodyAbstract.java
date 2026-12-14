package demo;

public enum EnumBodyAbstract {
    ADD {
        @Override
        int apply(int left, int right) {
            return left + right;
        }

        @Override
        String label() {
            return "plus";
        }
    },
    MUL {
        @Override
        int apply(int left, int right) {
            return left * right;
        }
    };

    abstract int apply(int left, int right);

    String label() {
        return "plain";
    }

    public static void main(String[] args) {
        System.out.println(ADD.apply(2, 3));
        System.out.println(MUL.apply(2, 3));
        System.out.println(ADD.label());
        System.out.println(MUL.label());
        System.out.println(ADD.ordinal());
        System.out.println(MUL.name());
    }
}
