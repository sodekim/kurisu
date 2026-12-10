package edge;

public class ExtraParams {
    private final String first;
    private final int second;

    public ExtraParams(String first, int second, boolean flag) {
        this.first = first;
        this.second = flag ? second : -second;
    }

    public String describe(String prefix, Object value, long count) {
        return prefix + first + second + value + count;
    }

    public static int combine(int left, int right, int... rest) {
        int sum = left + right;
        for (int value : rest) {
            sum += value;
        }
        return sum;
    }
}
