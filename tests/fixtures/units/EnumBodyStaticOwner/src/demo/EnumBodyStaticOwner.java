package demo;

public enum EnumBodyStaticOwner {
    A {
        @Override
        String describe() {
            return B.name() + helper() + Kind.X.label() + count();
        }

        @Override
        void bump() {
            counter += 2;
        }
    },
    B;

    String describe() {
        return "b";
    }

    void bump() {
        counter += 1;
    }

    static int count() {
        return counter;
    }

    static String helper() {
        return "h";
    }

    static int counter = 1;

    enum Kind {
        X {
            @Override
            String label() {
                return Y.name() + suffix();
            }
        },
        Y;

        String label() {
            return "y";
        }

        static String suffix() {
            return "s";
        }
    }

    public static void main(String[] args) {
        System.out.println(A.describe());
        A.bump();
        System.out.println(counter);
        B.bump();
        System.out.println(counter);
    }
}
