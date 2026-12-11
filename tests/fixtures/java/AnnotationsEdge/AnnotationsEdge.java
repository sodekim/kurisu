package demo;

import java.lang.annotation.ElementType;
import java.lang.annotation.Target;
import java.util.ArrayList;
import java.util.List;

@Target(ElementType.TYPE_USE)
@interface TypeAnnotation {
}

public class AnnotationsEdge {
    @SafeVarargs
    public final <E> List<E> varargs(E... values) {
        List<E> result = new ArrayList<E>();
        for (E value : values) {
            result.add(value);
        }
        return result;
    }

    public List<@TypeAnnotation String> typed(@TypeAnnotation String input) {
        List<String> result = new ArrayList<String>();
        result.add(input);
        return (List<@TypeAnnotation String>) (List<?>) result;
    }

    public static void main(String[] args) {
        AnnotationsEdge edge = new AnnotationsEdge();
        System.out.println(edge.varargs("a", "b").size());
        System.out.println(edge.typed("x").get(0));
    }
}
