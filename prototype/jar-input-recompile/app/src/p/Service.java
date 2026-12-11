package p;

import lib.Greeter;

public class Service {
    private final Greeter greeter = new Greeter("hello");

    public String message(String who) {
        return greeter.greet(who) + " " + lib.Version.NAME;
    }
}
