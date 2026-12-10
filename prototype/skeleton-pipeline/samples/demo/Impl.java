package demo;

import java.util.List;

public final class Impl extends Signatures<String> implements Runnable {

    public Impl() {
        super();
    }

    public Impl(String id, byte[] bytes) {
        super(id, bytes);
    }

    @Override
    public String pick(List<? super String> sink) {
        return "";
    }

    @Override
    public void run() {
    }
}
