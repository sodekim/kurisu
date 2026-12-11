package fail;

class Reassigned {
    static Runnable make() {
        int x = 1;
        Runnable r = new Runnable() {
            public void run() {
                System.out.println(x);
            }
        };
        x = 2;
        return r;
    }
}
