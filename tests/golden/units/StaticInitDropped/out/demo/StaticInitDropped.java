package demo;

public final class StaticInitDropped {
    static final int MARK;

    static {
        MARK = demo.Constants.compute(5);
    }

    private StaticInitDropped() {
        super();
        return;
    }
}
