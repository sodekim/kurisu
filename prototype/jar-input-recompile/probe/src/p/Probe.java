package p;

import java.lang.reflect.Method;

public class Probe {
    public static void main(String[] args) throws Exception {
        Outer o = new Outer();
        System.out.println("B|inner:" + o.new Inner().value());
        System.out.println("B|nested:" + new Outer.Nested().value());
        System.out.println("B|local:" + o.local(5));

        Object localInstance = o.localInstance(3);
        Method value = localInstance.getClass().getDeclaredMethod("value");
        value.setAccessible(true);
        System.out.println("B|localInstance:" + value.invoke(localInstance));

        System.out.println("B|anon:" + o.anon().get());

        HostFieldAnon hostField = new HostFieldAnon();
        System.out.println("B|hook:" + hostField.hook.get());

        System.out.println("B|switch:"
                + Switcher.describe(Color.RED) + "/"
                + Switcher.describe(Color.GREEN) + "/"
                + Switcher.describe(Color.BLUE));

        System.out.println("B|service:" + new Service().message("world"));
        System.out.println("B|version:" + lib.Version.value() + "/" + lib.Version.NAME);

        System.out.println("N|inner:" + o.new Inner().getClass().getName());
        System.out.println("N|anon:" + o.anon().getClass().getName());
        System.out.println("N|localInstance:" + localInstance.getClass().getName());
        System.out.println("N|hook:" + hostField.hook.getClass().getName());

        Class<?> hookClass = hostField.hook.getClass();
        System.out.println("R|hookAnonymous:" + hookClass.isAnonymousClass());
        System.out.println("R|hookEnclosing:" + hookClass.getEnclosingClass());
        System.out.println("R|hookSimple:[" + hookClass.getSimpleName() + "]");
        System.out.println("R|hookFieldSynthetic:"
                + hookClass.getDeclaredField("this$0").isSynthetic());
    }
}
