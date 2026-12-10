package probe;

/**
 * Deliberately outside the straight-line gate in spirit: the bytecode is
 * branch-free, but a value is read from a local *before* that local is
 * reassigned and consumed after the store. A Value DAG that inlines
 * LocalGet nodes at their use site prints the new value.
 */
public class Hazard {
    public int f(int x) {
        return x + (x = 2);
    }

    public static void main(String[] args) {
        System.out.println(new Hazard().f(10));
    }
}
