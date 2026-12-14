package demo;

/** T0 probe (P31): the static-prefix chain and the deep non-static chain. */
final class OuterLevelsProbe {
    public static void main(String[] args) {
        int deep = new OuterLevels().b().make().make().g();
        int statics = new OuterLevels.S().make().make().f();
        System.out.println("B|" + (deep + statics));
    }
}
