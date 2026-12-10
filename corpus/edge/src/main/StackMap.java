package edge;

import java.util.ArrayList;
import java.util.List;

public class StackMap {
    public static Object pick(int x, boolean flag) {
        Object value;
        if (flag) {
            value = new StringBuilder();
        } else {
            value = new int[3];
        }
        if (x > 0) {
            value = new Object();
        }
        return value;
    }

    public static int merge(int x) {
        int a;
        if (x > 0) {
            a = 1;
        } else {
            a = 2;
        }
        while (a < 10) {
            if (a == 5) {
                a = 7;
            } else {
                a++;
            }
        }
        return a;
    }

    public static List<String> loop(int n) {
        List<String> values = new ArrayList<String>();
        for (int i = 0; i < n; i++) {
            values.add(String.valueOf(i));
        }
        return values;
    }

    public static int tryMerge(int x) {
        try {
            if (x == 0) {
                return 10;
            }
            return 20 / x;
        } catch (ArithmeticException e) {
            return 30;
        }
    }
}
