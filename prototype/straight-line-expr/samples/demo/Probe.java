package demo;

import java.util.ArrayList;
import java.util.List;

/** Calls every method of the sample classes and prints the results. */
public class Probe {
    public static void main(String[] args) {
        System.out.println("mix=" + Arith.mix(11, 5));
        System.out.println("widen=" + new Arith().widen(7, 13L));
        System.out.println("real=" + new Arith().real(2.5, 3));
        System.out.println("scaled=" + Arith.scaled(1.5f, 4));
        System.out.println("narrow=" + new Arith().narrow(-12345));

        Locals locals = new Locals();
        System.out.println("squareSum=" + locals.squareSum(3, 4));
        System.out.println("chain=" + locals.chain(5));
        System.out.println("swapAndUse=" + locals.swapAndUse(9L, 2L));
        System.out.println("manyReads=" + locals.manyReads(6));

        Fields fields = new Fields();
        fields.x = 4;
        fields.y = 9;
        fields.label = "pt";
        fields.bump(3);
        System.out.println("sum=" + fields.sum());
        System.out.println("describe=" + fields.describe());
        System.out.println("readOther=" + fields.readOther(fields));
        System.out.println("counter=" + Fields.counter);

        Calls calls = new Calls();
        System.out.println("apply=" + calls.apply(-4));
        System.out.println("join=" + calls.join("  ab ", "  cd "));
        List<String> list = new ArrayList<String>();
        calls.invokeOn(list, "z");
        System.out.println("listSize=" + list.size());
        System.out.println("size=" + calls.size(list));

        Alloc alloc = new Alloc();
        System.out.println("builder=" + alloc.builder("n=", 7));
        System.out.println("freshPair=" + alloc.freshPair());
        Point p = alloc.point(3, -8);
        System.out.println("point=" + p.x + "," + p.y + " manhattan=" + p.manhattan());
        System.out.println("grid0=" + alloc.grid(4)[0]);
        System.out.println("matrix=" + alloc.matrix(2)[0][1]);

        int[] nums = { 1, 2, 3 };
        System.out.println("sum3=" + new Arrays().sum3(nums));
        long[] longs = { 5L, 6L };
        new Arrays().fill(longs, 9L);
        System.out.println("fill=" + longs[0] + "," + longs[1]);
        System.out.println("count=" + new Arrays().count(new String[] { "a", "b" }, "probe"));
        System.out.println("alloc=" + new Arrays().alloc(2, 1)[1][3]);
        System.out.println("pick=" + new Arrays().pick(new char[] { 'x', 'y' }, 1));
        System.out.println("bytes=" + new Arrays().bytes()[2]);
        System.out.println("longs=" + new Arrays().longs()[1]);

        Casts casts = new Casts();
        System.out.println("narrowS=" + casts.narrow("hi"));
        System.out.println("boxed=" + casts.boxed(Integer.valueOf(41)));
        System.out.println("kind=" + casts.kind("s") + "," + casts.kind(Integer.valueOf(1)));
        System.out.println("klass=" + casts.klass().getName());

        Strings strings = new Strings();
        System.out.println("concat=" + strings.concat("v", -2));
        System.out.println("build=" + strings.build("a", "bc"));
        System.out.println("literal=" + strings.literal());
        System.out.println("fmt=" + strings.fmt(12));
    }
}
