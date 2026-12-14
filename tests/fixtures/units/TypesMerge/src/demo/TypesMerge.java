package demo;

public class TypesMerge {
    public static Object mixed(boolean b) {
        return b ? "s" : Integer.valueOf(1);
    }

    public static Base pickBase(boolean b, Base base, Derived derived) {
        return b ? base : derived;
    }

    public static Base pickDerived(boolean b, Base base, Derived derived) {
        return b ? derived : base;
    }

    public static Top pickChain(boolean b, Top top, Leaf leaf) {
        return b ? top : leaf;
    }

    public static Object[] arrays(boolean b, String[] strings, Object[] objects) {
        return b ? strings : objects;
    }

    public static Object[] arraysReverse(boolean b, String[] strings, Object[] objects) {
        return b ? objects : strings;
    }

    public static Object commonAbstract(boolean b, Dog dog, Cat cat) {
        return b ? dog : cat;
    }

    public static Object commonInterface(boolean b, RunnableDog dog, RunnableCat cat) {
        return b ? dog : cat;
    }

    public static Object crossPackage(boolean b, CrossA a, CrossB other) {
        return b ? a : other;
    }

    public static void main(String[] args) {
        System.out.println(mixed(true));
        System.out.println(mixed(false));
        System.out.println(pickBase(true, new Base(), new Derived()).name());
        System.out.println(pickDerived(false, new Base(), new Derived()).name());
        System.out.println(pickChain(true, new Top(), new Leaf()).name());
        System.out.println(arrays(true, new String[] {"a"}, new Object[] {"b"}).length);
        System.out.println(arraysReverse(false, new String[] {"a"}, new Object[] {"b"}).length);
        System.out.println(((Animal) commonAbstract(true, new Dog(), new Cat())).name());
        System.out.println(((Marker) commonInterface(true, new RunnableDog(), new RunnableCat())).label());
        System.out.println(((other.PublicA) crossPackage(true, new CrossA(), new CrossB())).name());
    }
}
