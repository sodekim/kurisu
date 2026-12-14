package demo;

public enum EnumBodyStatic {
    ALPHA {
        String label() {
            return "a";
        }
    },
    BETA {
        String label() {
            return "b";
        }
    },
    PLAIN;

    static final java.util.Map<java.lang.String, java.lang.String> LABELS;

    static {
        LABELS = (java.util.Map) new java.util.HashMap();
        for (EnumBodyStatic value : EnumBodyStatic.values()) {
            java.util.Map t1 = EnumBodyStatic.LABELS;
            String t2 = value.name();
            Object t3 = t1.put(t2, value.label());
        }
    }

    private EnumBodyStatic() {
        return;
    }

    String label() {
        return "plain";
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println((String) EnumBodyStatic.LABELS.get("ALPHA"));
        java.io.PrintStream t1 = System.out;
        t1.println((String) EnumBodyStatic.LABELS.get("BETA"));
        java.io.PrintStream t2 = System.out;
        t2.println((String) EnumBodyStatic.LABELS.get("PLAIN"));
        java.io.PrintStream t3 = System.out;
        t3.println(EnumBodyStatic.PLAIN.label());
        return;
    }
}
