package demo;

enum EnumComplex {
    ALPHA(1), BETA(2);

    final int value;
    static int touched;

    EnumComplex(int value) {
        this.value = value;
        bump();
    }

    static void bump() {
        touched = touched + 1;
    }

    int doubled() {
        return value * 2;
    }

    public static void main(String[] args) {
        System.out.println(ALPHA.value);
        System.out.println(BETA.value);
        System.out.println(touched);
        System.out.println(ALPHA.doubled());
    }
}
