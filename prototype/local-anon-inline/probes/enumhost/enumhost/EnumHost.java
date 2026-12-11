package enumhost;

enum EnumHost {
    A {
        int v() {
            return 1;
        }
    },
    B {
        int v() {
            return 2;
        }
    };

    abstract int v();
}
