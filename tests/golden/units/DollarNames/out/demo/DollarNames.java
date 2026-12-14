package demo;

public class DollarNames {
    java.util.Map.Entry<String, Integer> entry;

    public DollarNames() {
        super();
        return;
    }

    static String inlineSelfReference() {
        class Self implements demo.DollarNames.Sink<String, Integer, Self> {
            Self() {
                super();
                return;
            }

            @Override
            public Integer size() {
                return 3;
            }
        }
        Self one = new Self();
        Self two = new Self();
        return one.size() + ":" + two.size();
    }

    static String inlineLiteral() {
        class Proxy {
            Proxy() {
                super();
                return;
            }

            String tag() {
                return "proxy";
            }
        }
        Proxy one = new Proxy();
        Proxy two = new Proxy();
        Class<?> type = Proxy.class;
        return type.getName() + ":" + one.tag() + two.tag();
    }

    static String standaloneSelfReference() {
        class Unused implements demo.DollarNames.Sink<String, Integer, Unused> {
            Unused() {
                super();
                return;
            }

            @Override
            public Integer size() {
                return 5;
            }
        }
        return "standalone";
    }

    static String hostMember() {
        class Host {
            Host() {
                super();
                return;
            }

            Host.Inner make() {
                return new Host.Inner();
            }

            class Inner {
                Inner() {
                    super();
                    return;
                }

                String tag() {
                    return "inner";
                }
            }
        }
        class User {
            User() {
                super();
                return;
            }

            String use(Host host) {
                return host.make().tag();
            }

            Host.Inner inner(Host host) {
                return host.make();
            }
        }
        return "host";
    }

    static interface Sink<A, B, C> {
        public abstract B size();
    }
}
