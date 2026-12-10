package demo;

public class FieldInitFinal {
    static int created;

    final int fixed = 7;

    int a = 2;

    String label = "label";

    final String tag;

    int computed = this.base();

    int partial;

    FieldInitFinal() {
        super();
        this.announce();
        this.tag = "d";
        return;
    }

    FieldInitFinal(int x) {
        this();
        this.partial = x;
        return;
    }

    FieldInitFinal(int x, int y) {
        super();
        this.announce();
        this.tag = new StringBuilder().append("p").append(x).toString();
        this.partial = y;
        return;
    }

    int base() {
        return 42;
    }

    void announce() {
        FieldInitFinal.created = FieldInitFinal.created + 1;
        return;
    }

    int total() {
        int t0 = 7 + this.a;
        return t0 + this.label.length() + this.computed + this.partial;
    }

    public static void main(String[] args) {
        FieldInitFinal first = new FieldInitFinal();
        java.io.PrintStream t0 = System.out;
        Class t1 = first.getClass();
        t0.println(7);
        System.out.println(first.a);
        System.out.println(first.label);
        System.out.println(first.tag);
        System.out.println(first.computed);
        System.out.println(first.partial);
        java.io.PrintStream t2 = System.out;
        t2.println(first.total());
        System.out.println(FieldInitFinal.created);
        FieldInitFinal second = new FieldInitFinal(11);
        System.out.println(second.partial);
        java.io.PrintStream t3 = System.out;
        t3.println(second.total());
        FieldInitFinal third = new FieldInitFinal(13, 17);
        System.out.println(third.tag);
        System.out.println(third.partial);
        java.io.PrintStream t4 = System.out;
        t4.println(third.total());
        System.out.println(FieldInitFinal.created);
        return;
    }
}
