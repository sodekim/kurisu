package demo;

public class LocalClassInput {
    int run() {
        class Local {
            int value() {
                return 1;
            }
        }
        return new Local().value();
    }
}
