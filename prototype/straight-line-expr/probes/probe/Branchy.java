package probe;

/**
 * Deliberately outside the straight-line gate: the prototype must reject these
 * method bodies and emit a compilable placeholder instead of guessing.
 */
public class Branchy {
    public int max(int a, int b) {
        if (a > b) {
            return a;
        }
        return b;
    }

    public int loop(int n) {
        int total = 0;
        for (int i = 0; i < n; i++) {
            total += i;
        }
        return total;
    }
}
