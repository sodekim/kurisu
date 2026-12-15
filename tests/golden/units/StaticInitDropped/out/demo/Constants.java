package demo;

public interface Constants {
    public static final int FOLDED = Constants.compute(7);

    public static final int AFTER_SIDE_EFFECT = 0;

    public static final int NEVER_FOLDED = 9;

    public static int compute(int seed) {
        return seed * 2;
    }
}
