package edge;

import java.util.ArrayList;
import java.util.List;

@Deprecated
public class Annotations {
    @TypeAnnotation
    private String field;

    @Deprecated
    @SuppressWarnings("unchecked")
    public List<@TypeAnnotation String> typed(@TypeAnnotation String input) {
        List<String> result = new ArrayList<String>();
        result.add(input);
        return (List<@TypeAnnotation String>) (List<?>) result;
    }

    @SafeVarargs
    public final <E> List<E> varargs(E... values) {
        List<E> result = new ArrayList<E>();
        for (E value : values) {
            result.add(value);
        }
        return result;
    }
}
