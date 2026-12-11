package demo;

public class CtorHeadOpaque extends demo.OpaqueBase {
    public CtorHeadOpaque() {
        super(() -> 7);
        return;
    }

    public static void main(String[] args) {
        CtorHeadOpaque t0 = new CtorHeadOpaque();
        return;
    }
}
