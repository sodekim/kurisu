package edge;

import java.util.function.BiFunction;
import java.util.function.Function;
import java.util.function.Supplier;

public class MethodRefs {
    public String instance(String value) {
        return value + "!";
    }

    public static String statik(String value) {
        return value + "?";
    }

    public static Supplier<String> superRef() {
        return new MethodRefs()::toString;
    }

    public static Function<String, String> bound(MethodRefs target) {
        return target::instance;
    }

    public static BiFunction<MethodRefs, String, String> unbound() {
        return MethodRefs::instance;
    }

    public static Function<String, String> staticRef() {
        return MethodRefs::statik;
    }

    public static Supplier<StringBuilder> constructor() {
        return StringBuilder::new;
    }

    public static BiFunction<Integer, Integer, Integer> unboxed() {
        return Math::max;
    }
}
