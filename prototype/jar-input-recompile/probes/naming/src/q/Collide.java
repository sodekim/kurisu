package q;

// Input side of the naming probe: field-initializer anonymous class is $1,
// method anonymous class is $2. The package-private field keeps access$ out
// of the picture so the name collision is the only variable.
public class Collide {
    int n = 1;

    public final Runnable field = new Runnable() {
        public void run() {
            System.out.println("field:" + (n + 1));
        }
    };

    public Runnable method() {
        return new Runnable() {
            public void run() {
                System.out.println("method:" + (n + 2));
            }
        };
    }
}
