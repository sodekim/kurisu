package demo;

class ParentInnerHost {
    class Base {
        int base;

        Base(int base) {
            this.base = base;
        }
    }
}

public class ParentInner extends ParentInnerHost.Base {
    ParentInner(ParentInnerHost outer, int base) {
        outer.super(base);
    }
}
