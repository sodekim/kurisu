package demo;

public class CtorHeadOpaque extends OpaqueBase {
    public CtorHeadOpaque() {
        super(() -> 7);
    }

    public static void main(String[] args) {
        new CtorHeadOpaque();
    }
}

class OpaqueBase {
    OpaqueBase(java.util.function.IntSupplier supplier) {
        System.out.println(supplier.getAsInt());
    }
}
