package net.minecraft.client.main;

import java.nio.file.*;
import java.util.*;

public class Main {
    public static void main(String[] args) throws Exception {
        System.out.println("FAKE-GAME started with " + args.length + " args");
        System.out.println("args=" + String.join(" ", args));
        System.out.println("java.version=" + System.getProperty("java.version"));
        System.out.println("library.path=" + System.getProperty("java.library.path"));
        System.out.println("log4j=" + System.getProperty("log4j.configurationFile"));
        System.out.println("prop.ferrite.e2e=" + System.getProperty("ferrite.e2e"));
        System.out.println("lib=" + com.example.Lib.hello());
        System.out.println("classpath=" + System.getProperty("java.class.path"));
        Map<String, String> a = new HashMap<>();
        for (int i = 0; i + 1 < args.length; i += 2) a.put(args[i], args[i + 1]);
        Path natives = Paths.get(System.getProperty("java.library.path"), "libfake.so");
        System.out.println("natives.present=" + Files.exists(natives));
        Path index = Paths.get(a.get("--assetsDir"), "indexes", a.get("--assetIndex") + ".json");
        System.out.println("assetIndex.present=" + Files.exists(index));
        System.out.println("cwd=" + Paths.get("").toAbsolutePath());
        if (System.getProperty("ferrite.probe.secret") != null) probe(a);
        if (System.getProperty("ferrite.e2e.write") != null) {
            // Files the "game" writes into its game directory, comma-separated.
            for (String f : System.getProperty("ferrite.e2e.write").split(",")) {
                Path p = Paths.get(a.get("--gameDir")).resolve(f);
                Files.createDirectories(p.getParent());
                Files.write(p, "written by the fake game\n".getBytes());
            }
        }
        logEvent("INFO", "Setting user: " + a.get("--username"), null);
        logEvent("ERROR", "FAKE-GAME two\nlines", "java.lang.Exception: <fake>\r\n\tat a.B.c(B.java:1)\r\n");
        System.err.println("FAKE-GAME stderr line");
        if (System.getProperty("ferrite.e2e.stayMillis") != null) {
            // Keep running for a while, like a real game (for stopping it
            // from the launcher).
            long until = System.currentTimeMillis() + Long.parseLong(System.getProperty("ferrite.e2e.stayMillis"));
            for (int tick = 1; System.currentTimeMillis() < until; tick++) {
                Thread.sleep(500);
                System.out.println("FAKE-GAME tick " + tick);
            }
        }
    }

    // Logs as the game does with the logging configuration of its version:
    // an XML event of log4j.
    static void logEvent(String level, String message, String trace) {
        String event = "  <log4j:Event logger=\"net.minecraft.client.Minecraft\" timestamp=\"" + System.currentTimeMillis()
            + "\" level=\"" + level + "\" thread=\"Render thread\">\r\n"
            + "    <log4j:Message><![CDATA[" + message + "]]></log4j:Message>\r\n";
        if (trace != null) event += "    <log4j:Throwable><![CDATA[" + trace + "]]></log4j:Throwable>\r\n";
        System.out.print(event + "  </log4j:Event>\r\n");
        System.out.flush();
    }

    // Reports what the process may touch, for the sandbox end-to-end checks.
    static void probe(Map<String, String> a) {
        Path game = Paths.get(a.get("--gameDir"));
        System.out.println("probe.gameWrite=" + tryWrite(game.resolve("probe.txt")));
        System.out.println("probe.secretRead=" + tryRead(Paths.get(System.getProperty("ferrite.probe.secret"))));
        System.out.println("probe.outsideWrite=" + tryWrite(Paths.get(System.getProperty("ferrite.probe.outside"))));
        System.out.println("probe.librariesWrite=" + tryWrite(Paths.get(System.getProperty("ferrite.probe.libs"), "planted.jar")));
        System.out.println("probe.librariesRead=" + Files.isReadable(Paths.get(System.getProperty("ferrite.probe.libs"))));
        System.out.println("probe.tmpWrite=" + tryWrite(Paths.get(System.getProperty("java.io.tmpdir"), "probe.tmp")));
        System.out.println("probe.tmpdir=" + System.getProperty("java.io.tmpdir"));
        System.out.println("probe.env.secret=" + System.getenv("FERRITE_E2E_SECRET"));
        String result;
        try (java.net.Socket s = new java.net.Socket()) {
            s.connect(new java.net.InetSocketAddress("127.0.0.1", Integer.parseInt(System.getProperty("ferrite.probe.port"))), 2000);
            result = "ok";
        } catch (Exception e) {
            result = "denied";
        }
        System.out.println("probe.tcp=" + result);
    }

    static String tryWrite(Path p) {
        try {
            Files.write(p, "x".getBytes());
            return "ok";
        } catch (Exception e) {
            return "denied";
        }
    }

    static String tryRead(Path p) {
        try {
            Files.readAllBytes(p);
            return "ok";
        } catch (Exception e) {
            return "denied";
        }
    }
}
