package edge;

public class Synchronized {
    private final Object lock = new Object();
    private final Object other = new Object();
    private int value;

    public void block(int v) {
        synchronized (lock) {
            value = v;
        }
    }

    public int loop(int n) {
        int sum = 0;
        synchronized (lock) {
            for (int i = 0; i < n; i++) {
                sum += i;
            }
        }
        return sum;
    }

    public int ret(int v) {
        synchronized (lock) {
            if (v < 0) {
                return -v;
            }
            return v + 1;
        }
    }

    public void nested() {
        synchronized (lock) {
            synchronized (other) {
                value++;
            }
        }
    }

    public void empty() {
        synchronized (lock) {
        }
    }
}
