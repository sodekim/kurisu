package demo;

public enum EnumBody {
    RED {
        @Override
        int rank() {
            return 1;
        }
    },
    GREEN {
        int extra = 4;
        String label;

        {
            label = "g" + extra;
        }

        @Override
        int rank() {
            return extra + label.length();
        }
    },
    BLUE;

    int rank() {
        return 0;
    }

    public static void main(String[] args) {
        System.out.println(RED.rank());
        System.out.println(GREEN.rank());
        System.out.println(BLUE.rank());
        System.out.println(RED.name());
        System.out.println(values().length);
        System.out.println(RED.getClass().getName().startsWith("demo.EnumBody"));
    }
}
