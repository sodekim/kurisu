package demo;

public class Point {
    public int x;
    public int y;

    public Point(int x, int y) {
        this.x = x;
        this.y = y;
    }

    public int manhattan() {
        return Math.abs(x) + Math.abs(y);
    }
}
