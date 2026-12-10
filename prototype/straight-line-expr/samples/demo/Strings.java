package demo;

public class Strings {
    public String concat(String a, int n) {
        return a + "-" + n;
    }

    public String build(String a, String b) {
        StringBuilder sb = new StringBuilder();
        sb.append(a).append(b);
        sb.append(a.length());
        return sb.toString();
    }

    public String literal() {
        return "tab\tquote\"back\\slash";
    }

    public String fmt(int n) {
        return String.format("%d-%s", Integer.valueOf(n), "x");
    }
}
