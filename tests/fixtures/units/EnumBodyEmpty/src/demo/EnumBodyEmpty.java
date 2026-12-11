package demo;

public enum EnumBodyEmpty {
    A {},
    B;

    int rank() {
        return 1;
    }

    public static void main(String[] args) {
        System.out.println(A.rank());
        System.out.println(B.rank());
        System.out.println(A.getClass() == B.getClass());
        System.out.println(A.getClass().getName().startsWith("demo.EnumBodyEmpty"));
    }
}
