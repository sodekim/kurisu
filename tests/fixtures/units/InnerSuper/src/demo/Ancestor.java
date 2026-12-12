package demo;

/**
 * The enclosing class of a member class that another class inherits from a
 * *subclass* of this one: {@code InnerSuper extends Ancestor} and
 * {@code InnerSuper.ViaSuper extends Base}: the implicit enclosing instance is
 * an {@code InnerSuper}, which is an {@code Ancestor}.
 */
class Ancestor {
    class Base {
        final int y;

        Base(int y) {
            this.y = y;
        }

        int value() {
            return y;
        }
    }
}
