package demo;

public enum EnumBodyMembers {
    ONE {
        static final String TAG = "one";

        Helper helper = new Helper(1);

        Runnable task = (Runnable) new Runnable() {
                public void run() {
                    java.io.PrintStream t0 = System.out;
                    t0.println(new StringBuilder().append("task ").append(helper.value).toString());
                    return;
                }
            };

        String describe() {
            this.task.run();
            return new StringBuilder().append("one").append(this.helper.value).toString();
        }

        class Helper {
            final int value;

            Helper(int value) {
                super();
                this.value = value;
                return;
            }
        }
    },
    TWO;

    private EnumBodyMembers() {
        return;
    }

    String describe() {
        return "two";
    }

    public static void main(String[] args) {
        java.io.PrintStream t0 = System.out;
        t0.println(EnumBodyMembers.ONE.describe());
        java.io.PrintStream t1 = System.out;
        t1.println(EnumBodyMembers.TWO.describe());
        return;
    }
}
