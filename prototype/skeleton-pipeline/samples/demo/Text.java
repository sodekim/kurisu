package demo;

public interface Text {

    byte BYTE = 7;
    short SHORT = 300;
    char CHAR = '中';
    boolean FLAG = true;
    float FLOAT = 0.5f;
    double DOUBLE = 2.25;
    long LONG = 4294967296L;

    String QUOTE = "a\"b\\c\n\t";
    String EMPTY = "";
    String UNICODE = "中文";
    String BROKEN_SURROGATE = "\uD800";

    String echo(String input);
}
