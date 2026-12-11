package unusedinit;

class UnusedInitLocal {
    {
        class L {
            int v() {
                return 1;
            }
        }
    }

    static {
        class S {
            int v() {
                return 2;
            }
        }
    }
}
