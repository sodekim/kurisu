package demo;

import java.util.HashMap;
import java.util.Map;

public enum EnumBodyStatic {
    ALPHA {
        @Override
        String label() {
            return "a";
        }
    },
    BETA {
        @Override
        String label() {
            return "b";
        }
    },
    PLAIN;

    static final Map<String, String> LABELS = new HashMap<String, String>();

    static {
        for (EnumBodyStatic value : values()) {
            LABELS.put(value.name(), value.label());
        }
    }

    String label() {
        return "plain";
    }

    public static void main(String[] args) {
        System.out.println(LABELS.get("ALPHA"));
        System.out.println(LABELS.get("BETA"));
        System.out.println(LABELS.get("PLAIN"));
        System.out.println(PLAIN.label());
    }
}
