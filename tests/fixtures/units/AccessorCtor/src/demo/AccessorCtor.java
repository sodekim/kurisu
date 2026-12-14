package demo;

import java.util.function.Supplier;

public class AccessorCtor {
    static class Box {
        private final int value;

        private Box(int value) {
            this.value = value;
        }

        int read() {
            return value;
        }
    }

    Supplier<Integer> maker() {
        return () -> {
            class Maker {
                int value() {
                    Box box = new Box(7);
                    return box.read();
                }
            }
            return new Maker().value();
        };
    }

    public static void main(String[] args) {
        System.out.println("C" + new AccessorCtor().maker().get());
    }
}
