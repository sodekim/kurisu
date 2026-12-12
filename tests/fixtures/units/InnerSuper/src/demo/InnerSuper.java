package demo;

/**
 * A non-static member class whose superclass is another non-static member class
 * of the same enclosing instance. `super(...)` is the legal source form: javac
 * re-inserts the enclosing instance that the bytecode passes explicitly.
 *
 * <p>Covers a constructor with arguments, the no-argument form, a member class
 * that is inherited again by a sibling, a private super constructor that javac
 * exposes through a synthetic accessor constructor, and a superclass whose
 * enclosing class is a *supertype* of this class's enclosing class.
 */
public class InnerSuper extends Ancestor {
    final int seed = 3;

    class Base {
        final int x;

        Base(int x) {
            this.x = x;
        }

        int value() {
            return x + seed;
        }
    }

    class Sub extends Base {
        Sub(int x) {
            super(x);
        }

        int twice() {
            return value() * 2;
        }
    }

    class SubSub extends Sub {
        SubSub() {
            super(5);
        }
    }

    class Plain {
        final int mark;

        Plain() {
            this.mark = 11;
        }
    }

    class PlainSub extends Plain {
        PlainSub() {
            super();
        }
    }

    private class Hidden {
        final int y;

        private Hidden(int y) {
            this.y = y;
        }

        int peek() {
            return y;
        }
    }

    class Leak extends Hidden {
        Leak(int y) {
            super(y);
        }
    }

    class ViaSuper extends Ancestor.Base {
        ViaSuper() {
            super(6);
        }
    }

    int run() {
        return new Sub(4).twice()
                + new SubSub().twice()
                + new PlainSub().mark
                + new Leak(9).peek()
                + new ViaSuper().value();
    }
}
