package demo;

public class Illegal {
    class Inner {
        int value() {
            return 3;
        }
    }

    Runnable make() {
        return () -> {
            class Local extends Inner {
                int value() {
                    return 4;
                }
            }
            System.out.println(new Local().value());
        };
    }

    public static void main(String[] args) {
        new Illegal().make().run();
    }
}
