package demo;

public class TypesMerge {
    public TypesMerge() {
        super();
        return;
    }

    public static Object mixed(boolean b) {
        return !b ? Integer.valueOf(1) : "s";
    }

    public static demo.Base pickBase(boolean b, demo.Base base, demo.Derived derived) {
        return !b ? derived : base;
    }

    public static demo.Base pickDerived(boolean b, demo.Base base, demo.Derived derived) {
        return !b ? base : derived;
    }

    public static demo.Top pickChain(boolean b, demo.Top top, demo.Leaf leaf) {
        return !b ? leaf : top;
    }

    public static Object[] arrays(boolean b, String[] strings, Object[] objects) {
        return !b ? objects : (Object[]) strings;
    }

    public static Object[] arraysReverse(boolean b, String[] strings, Object[] objects) {
        return !b ? (Object[]) strings : objects;
    }

    public static Object commonAbstract(boolean b, demo.Dog dog, demo.Cat cat) {
        return !b ? cat : dog;
    }

    public static Object commonInterface(boolean b, demo.RunnableDog dog, demo.RunnableCat cat) {
        return !b ? cat : dog;
    }

    public static Object crossPackage(boolean b, demo.CrossA a, demo.CrossB other) {
        return !b ? other : a;
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(TypesMerge.mixed(true));
        java.io.PrintStream t1 = System.out;
        t1.println(TypesMerge.mixed(false));
        java.io.PrintStream t2 = System.out;
        demo.Base t3 = new demo.Base();
        t2.println(TypesMerge.pickBase(true, t3, new demo.Derived()).name());
        java.io.PrintStream t4 = System.out;
        demo.Base t5 = new demo.Base();
        t4.println(TypesMerge.pickDerived(false, t5, new demo.Derived()).name());
        java.io.PrintStream t6 = System.out;
        demo.Top t7 = new demo.Top();
        t6.println(TypesMerge.pickChain(true, t7, new demo.Leaf()).name());
        java.io.PrintStream t8 = System.out;
        String[] t9 = new String[] { "a" };
        Object[] t10 = new Object[] { "b" };
        t8.println(TypesMerge.arrays(true, t9, t10).length);
        java.io.PrintStream t11 = System.out;
        String[] t12 = new String[] { "a" };
        Object[] t13 = new Object[] { "b" };
        t11.println(TypesMerge.arraysReverse(false, t12, t13).length);
        java.io.PrintStream t14 = System.out;
        demo.Dog t15 = new demo.Dog();
        t14.println(((demo.Animal) TypesMerge.commonAbstract(true, t15, new demo.Cat())).name());
        java.io.PrintStream t16 = System.out;
        demo.RunnableDog t17 = new demo.RunnableDog();
        t16.println(((demo.Marker) TypesMerge.commonInterface(true, t17, new demo.RunnableCat())).label());
        java.io.PrintStream t18 = System.out;
        demo.CrossA t19 = new demo.CrossA();
        t18.println(((other.PublicA) TypesMerge.crossPackage(true, t19, new demo.CrossB())).name());
        return;
    }
}
