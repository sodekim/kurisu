package lib;

public class Greeter {
    private final String prefix;

    public Greeter(String prefix) {
        this.prefix = prefix;
    }

    public String greet(String who) {
        return prefix + ", " + who;
    }
}
