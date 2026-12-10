package demo;

import java.util.ArrayList;
import java.util.List;

public class ForEach {
    static int arraySum(int[] values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    static int listSum(List<Integer> values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    static String join(String[] values) {
        StringBuilder builder = new StringBuilder();
        for (String value : values) {
            builder.append(value);
        }
        return builder.toString();
    }

    public static void main(String[] args) {
        System.out.println(arraySum(new int[] { 1, 2, 3 }));
        List<Integer> values = new ArrayList<Integer>();
        values.add(4);
        values.add(5);
        values.add(6);
        System.out.println(listSum(values));
        System.out.println(join(new String[] { "a", "b", "c" }));
    }
}
