package demo;

public class FieldInitFinal {
    static int created;
    final int fixed = 7;
    int a = 2;
    String label = "label";
    final String tag;
    int computed;
    int partial;

    {
        computed = base();
    }

    {
        announce();
    }

    FieldInitFinal() {
        tag = "d";
    }

    FieldInitFinal(int x) {
        this();
        partial = x;
    }

    FieldInitFinal(int x, int y) {
        tag = "p" + x;
        partial = y;
    }

    int base() {
        return 40 + 2;
    }

    void announce() {
        created = created + 1;
    }

    int total() {
        return fixed + a + label.length() + computed + partial;
    }

    public static void main(String[] args) {
        FieldInitFinal first = new FieldInitFinal();
        System.out.println(first.fixed);
        System.out.println(first.a);
        System.out.println(first.label);
        System.out.println(first.tag);
        System.out.println(first.computed);
        System.out.println(first.partial);
        System.out.println(first.total());
        System.out.println(created);
        FieldInitFinal second = new FieldInitFinal(11);
        System.out.println(second.partial);
        System.out.println(second.total());
        FieldInitFinal third = new FieldInitFinal(13, 17);
        System.out.println(third.tag);
        System.out.println(third.partial);
        System.out.println(third.total());
        System.out.println(created);
    }
}
