// The compile gate's probe (spec §9.4, ADR 0032 §3–§4).
//
// `javax.tools` is the only channel that yields the path, the line, the
// column, the kind and the `compiler.err.*` key of every diagnostic in one
// pass (ADR 0032 §3). The CLI forms each lose half of that: the default
// format has a path but no key, `-XDrawDiagnostics` has a key but only the
// basename.
//
// Protocol (stdout, one record per line, tab separated, UTF-8). Rust owns
// `argv`; this probe never invents an option:
//
//   GATE <probe>  1                     protocol version
//   GATE <jdk>    <java.version>
//   GATE <sources> <count>              entries read back from the list
//   GATE <diagnostic> <kind> <file> <line> <column> <code> <message>
//   GATE <exit>   <0|1>                 javac's own result, not this JVM's
//   GATE <end>                          the frame Rust requires
//   GATE <fatal>  <2|3|4> <message>     harness incident; the process exits
//                                       with the same code
//
// Exit codes follow javac's `Main.Result`: 0 OK, 1 ERROR (diagnostics), 2
// CMDERR (the command line or the configuration is wrong: a missing `-d`, an
// unknown flag, an empty source list), 3 SYSERR (the compiler is absent or an
// input could not be read), 4 ABNORMAL (javac crashed). Rust treats 2/3/4 as
// harness incidents and never as "the output tree does not compile" (ADR 0032
// §4).
//
// `-Xmaxerrs 0` really is unlimited: JDK 8's `Log` maps `n <= 0` to
// `Integer.MAX_VALUE`, while a large positive number or a typo silently falls
// back to the default 100.

import java.io.File;
import java.io.IOException;
import java.io.PrintStream;
import java.io.UnsupportedEncodingException;
import java.nio.charset.Charset;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import javax.tools.Diagnostic;
import javax.tools.DiagnosticCollector;
import javax.tools.JavaCompiler;
import javax.tools.JavaFileObject;
import javax.tools.StandardJavaFileManager;
import javax.tools.ToolProvider;

public final class GateProbe {
    private static final int OK = 0;
    private static final int ERRORS = 1;
    private static final int COMMAND = 2;
    private static final int SYSTEM = 3;
    private static final int ABNORMAL = 4;

    private static PrintStream out;

    public static void main(String[] argv) {
        try {
            out = new PrintStream(System.out, true, "UTF-8");
        } catch (UnsupportedEncodingException impossible) {
            System.exit(SYSTEM);
            return;
        }
        try {
            run(argv);
        } catch (Throwable failure) {
            fatal(ABNORMAL, describe(failure));
        }
    }

    /** `argv[0]` is the source list; every other argument is a javac option. */
    private static void run(String[] argv) {
        emit("probe", "1");
        emit("jdk", System.getProperty("java.version", ""));
        if (argv.length < 1) {
            fatal(COMMAND, "usage: GateProbe <sources-list> [javac options...]");
            return;
        }

        List<File> files = readList(new File(argv[0]));
        List<String> options = new ArrayList<String>();
        for (int index = 1; index < argv.length; index++) {
            options.add(argv[index]);
        }
        emit("sources", Integer.toString(files.size()));

        JavaCompiler compiler = ToolProvider.getSystemJavaCompiler();
        if (compiler == null) {
            fatal(SYSTEM, "ToolProvider.getSystemJavaCompiler() is null: run the probe on a JDK");
            return;
        }

        DiagnosticCollector<JavaFileObject> diagnostics = new DiagnosticCollector<JavaFileObject>();
        StandardJavaFileManager manager =
                compiler.getStandardFileManager(diagnostics, Locale.ENGLISH, Charset.forName("UTF-8"));

        JavaCompiler.CompilationTask task;
        try {
            task = compiler.getTask(
                    null,
                    manager,
                    diagnostics,
                    options,
                    null,
                    manager.getJavaFileObjectsFromFiles(files));
        } catch (IllegalArgumentException invalid) {
            fatal(COMMAND, "javac rejected the command line: " + invalid.getMessage());
            return;
        } catch (IllegalStateException invalid) {
            fatal(COMMAND, "javac rejected the configuration: " + invalid.getMessage());
            return;
        }
        if (task == null) {
            fatal(COMMAND, "javac returned no compilation task");
            return;
        }

        Boolean result;
        try {
            result = task.call();
        } catch (IllegalStateException invalid) {
            // A missing `-d`, an empty source list and other configuration
            // faults surface here; javac's CLI calls both of them CMDERR.
            fatal(COMMAND, "javac could not configure the output: " + invalid.getMessage());
            return;
        } catch (RuntimeException failure) {
            fatal(ABNORMAL, describe(failure));
            return;
        } catch (Error failure) {
            fatal(ABNORMAL, describe(failure));
            return;
        }
        if (result == null) {
            fatal(ABNORMAL, "javac returned no result");
            return;
        }

        for (Diagnostic<? extends JavaFileObject> diagnostic : diagnostics.getDiagnostics()) {
            emitDiagnostic(diagnostic);
        }
        int exit = result.booleanValue() ? OK : ERRORS;
        emit("exit", Integer.toString(exit));
        emit("end", "");
        System.exit(exit);
    }

    private static List<File> readList(File path) {
        List<String> lines;
        try {
            lines = Files.readAllLines(path.toPath(), Charset.forName("UTF-8"));
        } catch (IOException failure) {
            fatal(SYSTEM, "cannot read the source list " + path.getPath() + ": " + failure);
            return new ArrayList<File>();
        }
        List<File> files = new ArrayList<File>();
        for (String line : lines) {
            String trimmed = line.trim();
            if (trimmed.length() > 0) {
                files.add(new File(trimmed));
            }
        }
        return files;
    }

    private static void emitDiagnostic(Diagnostic<? extends JavaFileObject> diagnostic) {
        String file = "-";
        if (diagnostic.getSource() != null) {
            String name = diagnostic.getSource().getName();
            if (name != null && name.length() > 0) {
                file = name;
            }
        }
        out.println("GATE\tdiagnostic"
                + "\t" + diagnostic.getKind().name()
                + "\t" + clean(file)
                + "\t" + diagnostic.getLineNumber()
                + "\t" + diagnostic.getColumnNumber()
                + "\t" + clean(String.valueOf(diagnostic.getCode()))
                + "\t" + clean(String.valueOf(diagnostic.getMessage(Locale.ENGLISH))));
    }

    private static void emit(String tag, String value) {
        out.println("GATE\t" + tag + "\t" + clean(value));
    }

    private static void fatal(int code, String message) {
        out.println("GATE\tfatal\t" + code + "\t" + clean(message));
        out.flush();
        System.exit(code);
    }

    /** One record is one line: tabs and newlines inside a value become spaces. */
    private static String clean(String value) {
        return value.replace('\t', ' ').replace('\r', ' ').replace('\n', ' ');
    }

    private static String describe(Throwable failure) {
        return failure.getClass().getName() + ": " + failure.getMessage();
    }
}
