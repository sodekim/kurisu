package ext;

/** One arm of the merge; javac's merge type is `Object`, not `Base`. */
public class Left extends Base {
    @Override
    public String tag() {
        return "left";
    }
}
