package demo;

public class Derived extends demo.Base {
    public Derived() {
        super();
        return;
    }

    @Override
    public String name() {
        return "derived";
    }
}
