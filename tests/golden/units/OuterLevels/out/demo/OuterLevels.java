package demo;

public class OuterLevels {
    public OuterLevels() {
        super();
        return;
    }

    demo.OuterLevels.B b() {
        return new demo.OuterLevels.B();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        int t1 = new demo.OuterLevels.S().make().make().f();
        t0.println(t1 + new OuterLevels().b().make().make().g());
        return;
    }

    class B {
        int b = 5;

        B() {
            super();
            return;
        }

        demo.OuterLevels.B.C make() {
            return new demo.OuterLevels.B.C();
        }

        class C {
            int c = 7;

            C() {
                super();
                return;
            }

            demo.OuterLevels.B.C.D make() {
                return new demo.OuterLevels.B.C.D();
            }

            class D {
                D() {
                    super();
                    return;
                }

                int g() {
                    return demo.OuterLevels.B.this.b + demo.OuterLevels.B.C.this.c;
                }
            }
        }
    }

    static class S {
        int s = 2;

        S() {
            super();
            return;
        }

        demo.OuterLevels.S.M make() {
            return new demo.OuterLevels.S.M();
        }

        class M {
            int m = 3;

            M() {
                super();
                return;
            }

            demo.OuterLevels.S.M.N make() {
                return new demo.OuterLevels.S.M.N();
            }

            class N {
                N() {
                    super();
                    return;
                }

                int f() {
                    return demo.OuterLevels.S.M.this.m + demo.OuterLevels.S.this.s;
                }
            }
        }
    }
}
