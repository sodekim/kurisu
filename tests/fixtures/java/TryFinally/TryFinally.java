package demo;

public class TryFinally {
    static int ret(int n) {
        try {
            return n + 1;
        } finally {
            System.out.println("ret " + n);
        }
    }

    static int fallthrough(int n) {
        int r = 0;
        try {
            r = n * 2;
        } finally {
            System.out.println("fall " + r);
        }
        return r;
    }

    static void loopExits(int n) {
        for (int i = 0; i < n; i++) {
            try {
                if (i == 1) {
                    continue;
                }
                if (i == 3) {
                    break;
                }
                System.out.println("i=" + i);
            } finally {
                System.out.println("fin " + i);
            }
        }
    }

    static int thrower(int n) {
        try {
            try {
                if (n < 0) {
                    throw new IllegalArgumentException("neg");
                }
                return n;
            } finally {
                System.out.println("inner " + n);
            }
        } finally {
            System.out.println("outer " + n);
        }
    }

    public static void main(String[] args) {
        System.out.println(ret(1));
        System.out.println(fallthrough(3));
        loopExits(5);
        System.out.println(thrower(7));
        try {
            System.out.println(thrower(-7));
        } catch (IllegalArgumentException e) {
            System.out.println(e.getMessage());
        }
    }
}
