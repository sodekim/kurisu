package demo;

public enum EnumBodyAccess {
    ONE {
        @Override
        int value() {
            return secret + 1;
        }
    },
    TWO {
        @Override
        int value() {
            return secret + 2;
        }
    };

    private static final int secret = 40;

    abstract int value();

    static int secret() {
        return secret;
    }

    public static void main(String[] args) {
        System.out.println(ONE.value());
        System.out.println(TWO.value());
        System.out.println(secret());
    }
}
