package demo;

public class AssertStatement {
    static int state;

    static {
        boolean t0;
        t0 = !AssertStatement.class.desiredAssertionStatus();
        assert AssertStatement.state == 0 : "static";
        AssertStatement.state = 7;
    }

    AssertStatement(int x) {
        super();
        assert x >= 0 : x;
        return;
    }

    static void simple(int x) {
        assert x > 0;
        return;
    }

    static void message(int x) {
        assert x > 0 : new StringBuilder().append("bad ").append(x).toString();
        return;
    }

    static void shapes(int a, int b) {
        assert a > 0 && b > 0;
        assert a > 0 || b > 0;
        assert false;
        return;
    }

    static void detailPrimitive(boolean flag, int i, long l) {
        assert flag : i;
        assert flag : l;
        return;
    }

    static void detailFloating(boolean flag, float f, double d) {
        assert flag : f;
        assert flag : d;
        return;
    }

    static void detailChar(boolean flag, char c) {
        assert flag : c;
        assert flag : flag;
        return;
    }

    static void detailObject(boolean flag, int i) {
        assert flag : i;
        assert flag : "text";
        return;
    }

    static void loop(int n) {
        int i = 0;
        while (!(i >= n)) {
            assert i >= 0 : i;
            i++;
            continue;
        }
        return;
    }

    static void manual(int x) {
        if (x >= 0) {
            return;
        } else {
            throw new AssertionError("manual");
        }
    }

    public static void main(String[] args) {
        AssertStatement t0 = new AssertStatement(1);
        AssertStatement.simple(1);
        AssertStatement.message(2);
        AssertStatement.shapes(1, 1);
        AssertStatement.detailPrimitive(true, 1, 2L);
        AssertStatement.detailFloating(true, 3.0f, 4.0);
        AssertStatement.detailChar(true, 'x');
        AssertStatement.detailObject(true, 1);
        AssertStatement.loop(3);
        AssertStatement.manual(1);
        System.out.println(AssertStatement.state);
        return;
    }
}
