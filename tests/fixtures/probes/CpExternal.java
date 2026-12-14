package demo;

import ext.Left;
import ext.Right;

/** T0 probe (P10/P11): the same probe runs with and without the dependency. */
final class CpExternalProbe {
    public static void main(String[] args) {
        CpExternal unit = new CpExternal();
        System.out.println("B|" + unit.tag(true, new Left(), new Right()));
        System.out.println("B|" + unit.tag(false, new Left(), new Right()));
    }
}
