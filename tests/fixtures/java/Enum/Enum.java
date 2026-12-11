package demo;

public enum Enum {
    RED, GREEN;

    int weight = 3;

    int weight() {
        return weight + ordinal();
    }

    public static void main(String[] args) {
        System.out.println(values().length);
        System.out.println(valueOf("RED").name());
        System.out.println(GREEN.ordinal());
        System.out.println(RED.weight());
        System.out.println(RED.weight);
        System.out.println(values()[1].weight());
    }
}
