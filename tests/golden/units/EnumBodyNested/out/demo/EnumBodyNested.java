package demo;

public enum EnumBodyNested {
    LOCAL {
        String describe() {
            Runnable runnable = (Runnable) new Runnable() {
                    public void run() {
                        System.out.println("anon run");
                        return;
                    }
                };
            runnable.run();
            class Prefix {
                Prefix() {
                    super();
                    return;
                }

                String text() {
                    return "local:";
                }
            }
            return new Prefix().text() + this.suffix();
        }
    },
    PLAIN;

    private EnumBodyNested() {
        return;
    }

    String describe() {
        return "plain";
    }

    String suffix() {
        return "done";
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyNested.LOCAL.describe());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyNested.PLAIN.describe());
        return;
    }
}
