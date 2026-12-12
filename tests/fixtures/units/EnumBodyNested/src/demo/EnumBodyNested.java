package demo;

public enum EnumBodyNested {
    LOCAL {
        @Override
        String describe() {
            class Prefix {
                String text() {
                    return "local:";
                }
            }
            Runnable runnable = new Runnable() {
                @Override
                public void run() {
                    System.out.println("anon run");
                }
            };
            runnable.run();
            return new Prefix().text() + suffix();
        }
    },
    PLAIN;

    String describe() {
        return "plain";
    }

    String suffix() {
        return "done";
    }

    public static void main(String[] args) {
        System.out.println(LOCAL.describe());
        System.out.println(PLAIN.describe());
    }
}
