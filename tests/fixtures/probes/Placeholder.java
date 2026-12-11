package demo;

/** T0 probe (P13): only the healthy methods are called, the tree is complete. */
final class PlaceholderProbe {
    public static void main(String[] args) {
        System.out.println("B|" + Placeholder.tag());
    }
}
