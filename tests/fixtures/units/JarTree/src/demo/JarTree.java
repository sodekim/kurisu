package demo;

public class JarTree {
    static class Node {
        final int value;

        Node(int value) {
            this.value = value;
        }

        int twice() {
            return value * 2;
        }
    }

    int run(final int seed) {
        class Local {
            int plus(int x) {
                return x + seed;
            }
        }
        Node node = new Node(seed);
        return new Local().plus(node.twice()) + 1;
    }

    public static void main(String[] args) {
        System.out.println("T" + new JarTree().run(4));
    }
}
