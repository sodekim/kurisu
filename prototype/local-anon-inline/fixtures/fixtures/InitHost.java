package fixtures;

class InitHost {
    int seed = 2;
    static int sum;
    int v;

    {
        class L {
            int val() {
                return seed + 1;
            }
        }
        v = new L().val();
    }

    static {
        class S {
            int val() {
                return 9;
            }
        }
        sum = new S().val();
    }

    int run() {
        return v + sum;
    }
}
