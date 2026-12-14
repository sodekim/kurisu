package demo;

public class EnumBodyNestedEnum {
    enum Kind {
        SMALL {
            @Override
            int size() {
                return 1;
            }
        },
        LARGE {
            @Override
            int size() {
                return 100;
            }
        };

        int size() {
            return 0;
        }
    }

    /** P7 legal side: a *nested* promoted enum still restores `case CONST:`. */
    static int rank(Kind kind) {
        switch (kind) {
            case SMALL:
                return 1;
            case LARGE:
                return 2;
            default:
                return 0;
        }
    }

    public static void main(String[] args) {
        System.out.println(Kind.SMALL.size());
        System.out.println(Kind.LARGE.size());
        System.out.println(Kind.values().length);
        System.out.println(rank(Kind.SMALL) + rank(Kind.LARGE));
    }
}
