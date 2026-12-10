package demo;

public class AnonymousInput {
    Runnable make() {
        return new Runnable() {
            public void run() {
            }
        };
    }
}
