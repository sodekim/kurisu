package demo;

/** T0 probe (P32): concrete-parent, interface, and generic-bridge overrides. */
final class OverrideShapeProbe {
    public static void main(String[] args) {
        OverrideShape.Child child = new OverrideShape.Child();
        OverrideShape.Impl impl = new OverrideShape.Impl();
        OverrideShape.StringSource source = new OverrideShape.StringSource();
        System.out.println("B|" + child.value()
                + ":" + child.overload(4)
                + ":" + child.overload("xy")
                + ":" + OverrideShape.Child.helper()
                + ":" + impl.name()
                + ":" + impl.tag()
                + ":" + source.get());
    }
}
