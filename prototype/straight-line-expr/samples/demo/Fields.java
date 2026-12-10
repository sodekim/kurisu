package demo;

public class Fields {
    public int x;
    public int y;
    public long stamp;
    public String label;
    public static int counter;

    public int sum() {
        return this.x + this.y;
    }

    public void bump(int delta) {
        this.x += delta;
        this.y = this.y - delta;
        stamp = stamp + delta;
        counter = counter + 1;
    }

    public int readOther(Fields other) {
        return other.x + other.y + Fields.counter;
    }

    public String describe() {
        return label + ":" + x;
    }
}
