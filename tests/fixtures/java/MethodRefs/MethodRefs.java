package demo;

import java.util.ArrayList;
import java.util.function.Function;
import java.util.function.IntSupplier;
import java.util.function.IntUnaryOperator;
import java.util.function.Supplier;

public class MethodRefs extends ArrayList<String> {
    private final String tag;

    MethodRefs() {
        this("t");
    }

    MethodRefs(String tag) {
        this.tag = tag;
    }

    static int twice(int n) {
        return n * 2;
    }

    int tagLength() {
        return tag.length();
    }

    private int secret() {
        return 7;
    }

    @Override
    public int size() {
        return super.size() + 100;
    }

    static IntUnaryOperator staticRef() {
        return MethodRefs::twice;
    }

    static Function<String, Integer> unboundRef() {
        return String::length;
    }

    IntSupplier boundRef() {
        return this::tagLength;
    }

    static Function<String, MethodRefs> ctorRef() {
        return MethodRefs::new;
    }

    Supplier<Integer> superRef() {
        return super::size;
    }

    IntSupplier privateRef() {
        return this::secret;
    }

    public static void main(String[] args) {
        System.out.println(staticRef().applyAsInt(4));
        System.out.println(unboundRef().apply("abc"));
        MethodRefs refs = ctorRef().apply("xyz");
        System.out.println(refs.boundRef().getAsInt());
        System.out.println(refs.superRef().get());
        System.out.println(refs.privateRef().getAsInt());
        System.out.println(refs.size());
    }
}
