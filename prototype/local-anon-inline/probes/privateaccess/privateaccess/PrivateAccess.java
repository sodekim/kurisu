package privateaccess;

class PrivateAccess {
    private int secret = 42;

    int run() {
        Runnable r = new Runnable() {
            public void run() {
                System.out.println(secret);
            }
        };
        r.run();
        return secret;
    }
}
