package demo;

/**
 * P28: the `$` source-spelling rule (ADR 0033 §1). Every class name below has
 * to reach the output through the one spelling function: a class signature, a
 * class literal, and the `NameTable` fallback that a declaration or an
 * expression can hit.
 */
public class DollarNames {
    /** A generic interface whose third argument is the implementing class. */
    interface Sink<A, B, C> {
        B size();
    }

    /** A member-type reference whose signature has its own type arguments. */
    java.util.Map.Entry<String, Integer> entry;

    /** An inlined local class that names itself in its own signature. */
    static String inlineSelfReference() {
        class Self implements Sink<String, Integer, Self> {
            public Integer size() {
                return 3;
            }
        }
        Self one = new Self();
        Self two = new Self();
        return one.size() + ":" + two.size();
    }

    /** The class literal of a local class (`Package$1PackageInfoProxy`). */
    static String inlineLiteral() {
        class Proxy {
            String tag() {
                return "proxy";
            }
        }
        Proxy one = new Proxy();
        Proxy two = new Proxy();
        Class<?> type = Proxy.class;
        return type.getName() + ":" + one.tag() + two.tag();
    }

    /**
     * A standalone local class that names itself: the
     * `ReduceOps$1ReducingSink` shape. It has no use point, so it is written
     * as a same-package top-level class under its binary name.
     */
    static String standaloneSelfReference() {
        class Unused implements Sink<String, Integer, Unused> {
            public Integer size() {
                return 5;
            }
        }
        return "standalone";
    }

    /**
     * A member class of a standalone local host, named from a sibling local
     * class: `DollarNames$1Host.Inner`, never `DollarNames.1Host.Inner`.
     */
    static String hostMember() {
        class Host {
            class Inner {
                String tag() {
                    return "inner";
                }
            }

            Inner make() {
                return new Inner();
            }
        }
        class User {
            String use(Host host) {
                return host.make().tag();
            }

            Host.Inner inner(Host host) {
                return host.make();
            }
        }
        return "host";
    }
}
