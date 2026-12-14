package p;

/** N13: the enclosing class whose member class is the illegal superclass. */
class CascadeHost {
    class Base {
        int base;

        Base(int base) {
            this.base = base;
        }
    }
}
