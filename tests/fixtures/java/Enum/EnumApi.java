package demo;

enum EnumApi {
    ONLY(1);

    final int value;

    EnumApi(int value) {
        this.value = value;
    }

    int rank() {
        return ordinal();
    }
}
