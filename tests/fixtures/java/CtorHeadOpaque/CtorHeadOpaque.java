package demo;

public class CtorHeadOpaque extends OpaqueBase {
    public CtorHeadOpaque() {
        super(() -> 7);
    }
}

class OpaqueBase {
    OpaqueBase(java.util.function.IntSupplier supplier) {
        System.out.println(supplier.getAsInt());
    }
}
