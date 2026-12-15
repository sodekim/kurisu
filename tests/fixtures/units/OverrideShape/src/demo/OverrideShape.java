package demo;

/**
 * P32: `@Override` shape (ADR 0030 §5, ADR 0023 §9.1). The annotation is
 * synthesized from a read-only ancestor-member existence query: only Yes
 * prints, interface declaration classes never print it, and same-name shapes
 * that are not overrides (overload, static, private) stay unannotated.
 */
public class OverrideShape {
    static class Base {
        int value() {
            return 1;
        }

        int overload(String s) {
            return s.length();
        }

        static int helper() {
            return 5;
        }

        private int secret() {
            return 6;
        }
    }

    static class Child extends Base {
        @Override
        int value() {
            return 2;
        }

        // Same name, different parameters: not an override.
        int overload(int x) {
            return x;
        }

        // Static hiding and private redeclaration are not overrides.
        static int helper() {
            return 7;
        }

        private int secret() {
            return 8;
        }
    }

    interface Named {
        default String tag() {
            return "named";
        }
    }

    interface Shape extends Named {
        String name();

        // Valid in source, but the declaration class is an interface: no
        // `@Override` is synthesized for it.
        @Override
        default String tag() {
            return "shape:" + name();
        }

        // Redeclares an Object method; still an interface declaration class.
        String toString();
    }

    static class Impl implements Shape {
        @Override
        public String name() {
            return "impl";
        }

        @Override
        public String tag() {
            return "impl-tag";
        }
    }

    interface Source<T> {
        T get();
    }

    // javac emits a synthetic bridge `Object get()`; the dropped bridge leaves
    // the covariant `String get()` to match the generic interface method.
    static class StringSource implements Source<String> {
        @Override
        public String get() {
            return "value";
        }
    }

    public static void main(String[] args) {
        System.out.println(new Child().value()
                + ":" + new Child().overload(4)
                + ":" + new Child().overload("xy")
                + ":" + Child.helper()
                + ":" + new Impl().name()
                + ":" + new Impl().tag()
                + ":" + new StringSource().get());
    }
}
