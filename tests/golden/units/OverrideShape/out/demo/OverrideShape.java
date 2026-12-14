package demo;

public class OverrideShape {
    public OverrideShape() {
        super();
        return;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(new demo.OverrideShape.Child().value() + ":" + new demo.OverrideShape.Child().overload(4) + ":" + new demo.OverrideShape.Child().overload("xy") + ":" + demo.OverrideShape.Child.helper() + ":" + new demo.OverrideShape.Impl().name() + ":" + new demo.OverrideShape.Impl().tag() + ":" + new demo.OverrideShape.StringSource().get());
        return;
    }

    static class Base {
        Base() {
            super();
            return;
        }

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

    static class Child extends demo.OverrideShape.Base {
        Child() {
            super();
            return;
        }

        @Override
        int value() {
            return 2;
        }

        int overload(int x) {
            return x;
        }

        static int helper() {
            return 7;
        }

        private int secret() {
            return 8;
        }
    }

    static class Impl implements demo.OverrideShape.Shape {
        Impl() {
            super();
            return;
        }

        @Override
        public String name() {
            return "impl";
        }

        @Override
        public String tag() {
            return "impl-tag";
        }
    }

    static interface Named {
        public default String tag() {
            return "named";
        }
    }

    static interface Shape extends demo.OverrideShape.Named {
        public abstract String name();

        public default String tag() {
            StringBuilder t0 = new StringBuilder().append("shape:");
            return t0.append(this.name()).toString();
        }

        public abstract String toString();
    }

    static interface Source<T> {
        public abstract T get();
    }

    static class StringSource implements demo.OverrideShape.Source<String> {
        StringSource() {
            super();
            return;
        }

        @Override
        public String get() {
            return "value";
        }
    }
}
