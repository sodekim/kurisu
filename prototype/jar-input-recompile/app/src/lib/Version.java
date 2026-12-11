package lib;

// Same FQN as the dependency in lib.jar. The input unit must win at
// decompile time, and the output source must win at recompile time.
public class Version {
    public static final String NAME = "lib-v2";

    public static int value() {
        return 2;
    }
}
