package demo;

import ext.Base;
import ext.Left;
import ext.Right;

/**
 * P10/P11: the merge point of a ternary over two unrelated classes is `Object`,
 * so the common supertype is only findable with the external metadata on the
 * classpath (ADR 0023 §5). Without `-cp` the hierarchy is unknown and the
 * output keeps the merge type — either way the tree must recompile and behave.
 */
public class CpExternal {
    Object pick(boolean flag, Left left, Right right) {
        return flag ? left : right;
    }

    String tag(boolean flag, Left left, Right right) {
        return ((Base) pick(flag, left, right)).tag();
    }
}
