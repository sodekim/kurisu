package edge;

public class Anonymous {
    public Runnable task(final int value) {
        return new Runnable() {
            @Override
            public void run() {
                System.out.println(value);
            }
        };
    }

    public int use(int value) {
        Runnable runnable = task(value);
        runnable.run();
        return value;
    }
}
