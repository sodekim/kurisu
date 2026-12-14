package p;

/** T0 probe: behaviour of the single surviving class. */
final class UnsupportedEntryProbe {
    public static void main(String[] args) {
        System.out.println("B|" + new A().tag());
    }
}
