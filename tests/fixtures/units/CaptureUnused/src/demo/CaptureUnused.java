package demo;

public class CaptureUnused {
    int base = 2;

    int multi(final int a) {
        class Multi {
            Multi() {
                this(0);
            }

            Multi(int x) {
                System.out.println("C" + (a + x));
            }
        }
        new Multi();
        new Multi(3);
        return 0;
    }

    void unused(final int q) {
        class Unused {
            int value() {
                return q + base;
            }
        }
    }

    public static void main(String[] args) {
        CaptureUnused unit = new CaptureUnused();
        System.out.println("R" + unit.multi(2));
        unit.unused(1);
    }
}
