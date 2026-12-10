package demo;

public class LocalAnonRef {
    int run() {
        class Local {
            int value() {
                return 3;
            }
        }
        Local local = new Local();
        return local.value();
    }
}
