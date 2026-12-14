package demo;

public class FoldMember {
    static int total = 1;

    static class Inner {
        int boost(final int x) {
            class Local {
                int value() {
                    return x + total;
                }
            }
            return new Local().value();
        }
    }

    public static void main(String[] args) {
        System.out.println("M" + new Inner().boost(5));
    }
}
