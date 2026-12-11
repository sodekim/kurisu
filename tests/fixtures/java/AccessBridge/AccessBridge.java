package demo;

public class AccessBridge {
    static class Holder {
        private int value = 7;
    }

    int read(Holder holder) {
        return holder.value;
    }
}
