package demo;

import java.io.IOException;

public interface Contract {

    int ANSWER = 42;
    String NAME = "contract";
    long BIG = 4294967296L;

    void run(String input) throws IOException;

    default int twice(int x) {
        return x * 2;
    }

    static Contract of() {
        return null;
    }

    <R> R map(R input);
}
