package demo;

enum EnumComplexStatic {
    ALPHA(1), BETA(2), GAMMA(3);

    final int value;
    static int total;
    static String order;

    static {
        total = ALPHA.value + BETA.value + GAMMA.value;
        order = "abc";
    }

    EnumComplexStatic(int value) {
        this.value = value;
    }

    int doubled() {
        return value * 2;
    }

    public static void main(String[] args) {
        System.out.println(ALPHA.value);
        System.out.println(total);
        System.out.println(order);
        System.out.println(ALPHA.doubled() + GAMMA.doubled());
    }
}
