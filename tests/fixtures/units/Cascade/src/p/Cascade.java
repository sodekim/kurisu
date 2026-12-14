package p;

/**
 * N13: extending a non-static member class needs `outer.super(...)`, which no
 * constructor head can express — the host fails at class level
 * (`CtorUnrepresentable`, exit 6). Its member class cascades and must not
 * produce a second diagnostic (ADR 0017 §4).
 */
public class Cascade extends CascadeHost.Base {
    Cascade(CascadeHost outer, int base) {
        outer.super(base);
    }

    class Member {
        int value() {
            return 7;
        }
    }
}
