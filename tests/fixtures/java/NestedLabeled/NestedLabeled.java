package demo;

public class NestedLabeled {
    static int nested(int n) {
        int sum = 0;
        int i = 0;
        outer:
        while (i < n) {
            int j = 0;
            while (j < n) {
                i++;
                if (j == 2) {
                    continue outer;
                }
                if (i >= 8) {
                    break outer;
                }
                sum += i * 10 + j;
                j++;
            }
        }
        return sum;
    }

    static int labeledBlock(int n) {
        int sum = 0;
        block:
        {
            if (n > 0) {
                break block;
            }
            sum = 1;
        }
        return sum;
    }

    public static void main(String[] args) {
        System.out.println(nested(5) + " " + nested(3) + " " + labeledBlock(0)
                + " " + labeledBlock(1));
    }
}
