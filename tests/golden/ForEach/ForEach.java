package demo;

public class ForEach {
    public ForEach() {
        super();
        return;
    }

    static int arraySum(int[] values) {
        int sum = 0;
        for (int value : values) {
            sum += value;
        }
        return sum;
    }

    static int listSum(java.util.List<java.lang.Integer> values) {
        int sum = 0;
        for (Object v1 : values) {
            int value = (Integer) v1;
            sum += value;
        }
        return sum;
    }

    static String join(String[] values) {
        StringBuilder builder = new StringBuilder();
        for (String value : values) {
            StringBuilder t0 = builder.append(value);
        }
        return builder.toString();
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        int[] t1 = new int[] { 1, 2, 3 };
        t0.println(ForEach.arraySum(t1));
        java.util.List<java.lang.Integer> values = (java.util.List) new java.util.ArrayList();
        boolean t2 = values.add(Integer.valueOf(4));
        boolean t3 = values.add(Integer.valueOf(5));
        boolean t4 = values.add(Integer.valueOf(6));
        java.io.PrintStream t5 = System.out;
        t5.println(ForEach.listSum(values));
        java.io.PrintStream t6 = System.out;
        String[] t7 = new String[] { "a", "b", "c" };
        t6.println(ForEach.join(t7));
        return;
    }
}
