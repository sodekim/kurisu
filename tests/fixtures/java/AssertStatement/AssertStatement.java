package demo;

/**
 * P27: class-level atomic `assert` restoration (ADR 0030 §3). The class owns
 * its `$assertionsDisabled` field and `<clinit>` store; every guard must become
 * `Stmt::Assert` (no detail and with detail, `&&`/`||`, `assert false`, all
 * eight AssertionError overloads, constructor, `<clinit>` and loop body), and
 * the synthetic field/store must disappear as one class-level decision. The
 * hand-written `if (... ) throw new AssertionError(...)` in `manual` has no
 * field read and must stay untouched.
 */
public class AssertStatement {
    static int state;

    static {
        assert state == 0 : "static";
        state = 7;
    }

    AssertStatement(int x) {
        assert x >= 0 : x;
    }

    static void simple(int x) {
        assert x > 0;
    }

    static void message(int x) {
        assert x > 0 : "bad " + x;
    }

    static void shapes(int a, int b) {
        assert a > 0 && b > 0;
        assert a > 0 || b > 0;
        assert false;
    }

    static void detailPrimitive(boolean flag, int i, long l) {
        assert flag : i;
        assert flag : l;
    }

    static void detailFloating(boolean flag, float f, double d) {
        assert flag : f;
        assert flag : d;
    }

    static void detailChar(boolean flag, char c) {
        assert flag : c;
        assert flag : flag;
    }

    static void detailObject(boolean flag, int i) {
        assert flag : i;
        assert flag : "text";
    }

    static void loop(int n) {
        for (int i = 0; i < n; i++) {
            assert i >= 0 : i;
        }
    }

    static void manual(int x) {
        if (x < 0) {
            throw new AssertionError("manual");
        }
    }

    public static void main(String[] args) {
        new AssertStatement(1);
        simple(1);
        message(2);
        shapes(1, 1);
        detailPrimitive(true, 1, 2L);
        detailFloating(true, 3.0f, 4.0);
        detailChar(true, 'x');
        detailObject(true, 1);
        loop(3);
        manual(1);
        System.out.println(state);
    }
}
