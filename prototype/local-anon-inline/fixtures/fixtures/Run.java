package fixtures;

public final class Run {
    public static void main(String[] args) {
        Trace.reset();
        System.out.println("AnonCapture=" + new AnonCapture().run(5) + " hash=" + Trace.hash);
        System.out.println("LocalCapture=" + LocalCapture.run(4) + " hash=" + Trace.hash);
        System.out.println("CtorAnon=" + CtorAnon.run(6) + " hash=" + Trace.hash);
        System.out.println("InitHost=" + new InitHost().run() + " hash=" + Trace.hash);
        System.out.println("AnonField=" + new AnonField().run() + " hash=" + Trace.hash);
        System.out.println("LocalUnused=" + LocalUnused.run() + " hash=" + Trace.hash);
        System.out.println("LocalCtor=" + LocalCtor.run(2) + " hash=" + Trace.hash);
        System.out.println("AnonArg=" + AnonArg.run(3) + " hash=" + Trace.hash);
        Runnable r = AnonReturn.make(8);
        r.run();
        System.out.println("AnonReturn hash=" + Trace.hash);
        System.out.println("AnonCtorHost=" + new AnonCtorHost(9).run() + " hash=" + Trace.hash);
        System.out.println("AnonOuterValue=" + new AnonOuterValue().run() + " hash=" + Trace.hash);
        System.out.println("LocalInCtor=" + new LocalInCtor(4).run() + " hash=" + Trace.hash);
        System.out.println("LocalRunnable=" + LocalRunnable.run(6) + " hash=" + Trace.hash);
        System.out.println("AnonSnapshotLocal=" + AnonSnapshotLocal.run() + " hash=" + Trace.hash);
        System.out.println("LocalUnusedCapture=" + LocalUnusedCapture.run() + " hash=" + Trace.hash);
        System.out.println("calls=" + Trace.calls);
    }
}
