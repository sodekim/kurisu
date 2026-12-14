package demo;

public enum EnumBodyMembers {
    ONE {
        static final String TAG = "one";
        Helper helper = new Helper(1);
        Runnable task = new Runnable() {
            @Override
            public void run() {
                System.out.println("task " + helper.value);
            }
        };

        @Override
        String describe() {
            task.run();
            return TAG + helper.value;
        }

        class Helper {
            final int value;

            Helper(int value) {
                this.value = value;
            }
        }
    },
    TWO;

    String describe() {
        return "two";
    }

    public static void main(String[] args) {
        System.out.println(ONE.describe());
        System.out.println(TWO.describe());
    }
}
