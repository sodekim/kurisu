package demo;

public class Locals {
    public int squareSum(int a, int b) {
        int t = a + b;
        return t * t;
    }

    public int chain(int n) {
        int a = n + 1;
        a = a * 2;
        a += 7;
        a++;
        return a;
    }

    public long swapAndUse(long x, long y) {
        long tmp = x;
        x = y;
        y = tmp;
        return x - y;
    }

    public int manyReads(int v) {
        int doubled = v + v;
        int tripled = doubled + v;
        return tripled + doubled;
    }
}
