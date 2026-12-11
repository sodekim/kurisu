package demo;

public enum EnumBodyStaticOwner {
    A {
        String describe() {
            return EnumBodyStaticOwner.B.name() + EnumBodyStaticOwner.helper() + demo.EnumBodyStaticOwner.Kind.X.label() + EnumBodyStaticOwner.count();
        }

        void bump() {
            EnumBodyStaticOwner.counter += 2;
            return;
        }
    },
    B;

    static int counter;

    static {
        EnumBodyStaticOwner.counter = 1;
    }

    private EnumBodyStaticOwner() {
        return;
    }

    String describe() {
        return "b";
    }

    void bump() {
        EnumBodyStaticOwner.counter++;
        return;
    }

    static int count() {
        return EnumBodyStaticOwner.counter;
    }

    static String helper() {
        return "h";
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyStaticOwner.A.describe());
        EnumBodyStaticOwner.A.bump();
        System.out.println(EnumBodyStaticOwner.counter);
        EnumBodyStaticOwner.B.bump();
        System.out.println(EnumBodyStaticOwner.counter);
        return;
    }

    static enum Kind {
        X {
            String label() {
                return demo.EnumBodyStaticOwner.Kind.Y.name() + demo.EnumBodyStaticOwner.Kind.suffix();
            }
        },
        Y;

        private Kind() {
            return;
        }

        String label() {
            return "y";
        }

        static String suffix() {
            return "s";
        }
    }
}
