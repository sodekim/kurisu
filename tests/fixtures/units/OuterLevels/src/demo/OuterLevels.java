package demo;

/**
 * P31: two-level-and-deeper external instances. `this$k`'s `k` is the
 * immediate host's instance level (a `static` level does not advance it), while
 * the reads fold to the target class's `X.this` without chaining.
 */
public class OuterLevels {
    static class S {
        int s = 2;

        M make() {
            return new M();
        }

        class M {
            int m = 3;

            N make() {
                return new N();
            }

            class N {
                int f() {
                    return m + s;
                }
            }
        }
    }

    class B {
        int b = 5;

        C make() {
            return new C();
        }

        class C {
            int c = 7;

            D make() {
                return new D();
            }

            class D {
                int g() {
                    return b + c;
                }
            }
        }
    }

    B b() {
        return new B();
    }

    public static void main(String[] args) {
        System.out.println(new S().make().make().f()
                + new OuterLevels().b().make().make().g());
    }
}
