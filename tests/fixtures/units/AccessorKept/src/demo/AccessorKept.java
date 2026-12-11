package demo;

import java.util.function.Supplier;

public class AccessorKept {
    private int secret = 41;
    private String label = "s";

    Supplier<Integer> reader() {
        return () -> {
            class Reader {
                int read() {
                    return secret + label.length();
                }
            }
            return new Reader().read();
        };
    }

    public static void main(String[] args) {
        System.out.println("K" + new AccessorKept().reader().get());
    }
}
