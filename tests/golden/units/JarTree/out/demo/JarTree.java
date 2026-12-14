package demo;

public class JarTree {
    public JarTree() {
        super();
        return;
    }

    int run(int seed) {
        demo.JarTree.Node node = new demo.JarTree.Node(seed);
        class Local {
            Local() {
                super();
                return;
            }

            int plus(int x) {
                return x + seed;
            }
        }
        Local t0 = new Local();
        return t0.plus(node.twice()) + 1;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        StringBuilder t1 = new StringBuilder().append("T");
        t0.println(t1.append(new JarTree().run(4)).toString());
        return;
    }

    static class Node {
        final int value;

        Node(int value) {
            super();
            this.value = value;
            return;
        }

        int twice() {
            return this.value * 2;
        }
    }
}
