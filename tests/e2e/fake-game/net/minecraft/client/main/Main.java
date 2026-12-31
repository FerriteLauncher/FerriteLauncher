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
        System.out.println("env.LD_LIBRARY_PATH=" + System.getenv("LD_LIBRARY_PATH"));
        if (System.getProperty("ferrite.probe.secret") != null) probe(a);
        if (System.getProperty("ferrite.e2e.fetch") != null) fetch(System.getProperty("ferrite.e2e.fetch"));
        if (System.getProperty("ferrite.e2e.open") != null) open(Paths.get(a.get("--gameDir")));
        if (System.getProperty("ferrite.e2e.services") != null) {
            // Only the version with the fake authlib has it.
            Class.forName("com.mojang.authlib.EnvironmentParser").getMethod("probe", Map.class, String.class)
                .invoke(null, a, System.getProperty("ferrite.e2e.services"));
        }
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
        if (System.getProperty("ferrite.e2e.culprits") != null) culprits(Paths.get(a.get("--gameDir")));
        if (System.getProperty("ferrite.e2e.end") != null) end(Paths.get(a.get("--gameDir")));
        if (System.getProperty("ferrite.e2e.stayMillis") != null) {
            // Keep running for a while, like a real game (for stopping it
            // from the launcher).
            long until = System.currentTimeMillis() + Long.parseLong(System.getProperty("ferrite.e2e.stayMillis"));
            for (int tick = 1; System.currentTimeMillis() < until; tick++) {
                Thread.sleep(500);
                // A game at its title screen logs nothing.
                if (System.getProperty("ferrite.e2e.culprits") == null) System.out.println("FAKE-GAME tick " + tick);
            }
        }
    }

    // Writes to files, comma-separated, and asks how much room is left on the
    // drive of each. What fails is said as Java says it.
    static void open(Path game) {
        for (String name : System.getProperty("ferrite.e2e.open").split(",")) {
            Path path = game.resolve(name).normalize();
            try {
                System.out.println("open.room of " + name + "=" + (Files.getFileStore(path).getUsableSpace() > 0));
            } catch (Exception e) {
                System.out.println(e);
            }
            try {
                if (!Files.isDirectory(path)) Files.write(path, "x".getBytes());
                System.out.println("open." + name + "=ok");
            } catch (Exception e) {
                System.out.println(e);
            }
        }
    }

    // Has a problem with some mods: ferrite.e2e.culprits lists them, as
    // "a+b,c" for "a and b together, or c". With them it crashes, or with
    // ferrite.e2e.problem=line only prints a line. ferrite.e2e.undeclared
    // "x:y" makes it crash in another way with x but without y. Like a real
    // game it also changes its files, and logs when it has loaded.
    static void culprits(Path game) throws Exception {
        Set<String> mods = new TreeSet<>();
        Path dir = game.resolve("mods");
        if (Files.isDirectory(dir)) {
            try (DirectoryStream<Path> jars = Files.newDirectoryStream(dir, "*.jar")) {
                for (Path jar : jars) mods.add(jar.getFileName().toString().replace(".jar", ""));
            }
        }
        System.out.println("FAKE-GAME mods " + String.join(" ", mods));
        Files.createDirectories(game.resolve("config"));
        Files.write(game.resolve("config/kept.txt"), "changed by the game\n".getBytes());
        for (String mod : mods) Files.delete(dir.resolve(mod + ".jar"));
        if (Files.isDirectory(game.resolve("saves"))) {
            try (DirectoryStream<Path> worlds = Files.newDirectoryStream(game.resolve("saves"))) {
                for (Path world : worlds) Files.write(world.resolve("level.dat"), "damaged".getBytes());
            }
        }
        String[] undeclared = System.getProperty("ferrite.e2e.undeclared", ":").split(":", 2);
        if (mods.contains(undeclared[0]) && !mods.contains(undeclared[1])) {
            crash(game, "java.lang.NoClassDefFoundError: " + undeclared[1], "needs.Other.init(Other.java:7)");
        }
        for (String cause : System.getProperty("ferrite.e2e.culprits").split(",")) {
            if (!mods.containsAll(Arrays.asList(cause.split("\\+")))) continue;
            if ("line".equals(System.getProperty("ferrite.e2e.problem"))) {
                System.out.println("FAKE-GAME the sky is green");
            } else {
                crash(game, "java.lang.IllegalStateException: at " + System.nanoTime(), "bad.Mod.init(Mod.java:3)");
            }
        }
        logEvent("INFO", "Sound engine started", null);
    }

    // Ends as another game did: ferrite.e2e.end is the crash report it
    // wrote (.txt), or what it printed; ferrite.e2e.code its exit code.
    static void end(Path game) throws Exception {
        Path file = Paths.get(System.getProperty("ferrite.e2e.end"));
        if (file.toString().endsWith(".txt")) {
            Files.createDirectories(game.resolve("crash-reports"));
            Files.copy(file, game.resolve("crash-reports/crash-" + System.currentTimeMillis() + "-client.txt"));
        } else {
            System.out.println(new String(Files.readAllBytes(file), "UTF-8"));
        }
        System.exit(Integer.getInteger("ferrite.e2e.code", 255));
    }

    static void crash(Path game, String error, String frame) throws Exception {
        String report = "---- Minecraft Crash Report ----\n// Oops.\n\nDescription: Initializing game\n\n"
            + "java.lang.RuntimeException: Could not execute entrypoint stage 'main'\n\tat loader.Hooks.start(Hooks.java:52)\n"
            + "Caused by: " + error + "\n\tat knot//" + frame + "\n\t... 6 more\n\n\n"
            + "A detailed walkthrough of the error, its code path and all known details is as follows:\n";
        Files.createDirectories(game.resolve("crash-reports"));
        Files.write(game.resolve("crash-reports/crash-" + System.currentTimeMillis() + "-client.txt"), report.getBytes());
        System.exit(255);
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

    // Opens web addresses, tcp://HOST:PORT and file: ones, for the sandbox's rules.
    // One that is given with "?until=RESULT" is opened again until that is
    // its result.
    static void fetch(String addresses) throws Exception {
        System.out.println("fetch trusts " + System.getProperty("javax.net.ssl.trustStore", "Java's usual list"));
        for (String address : addresses.split(",")) {
            String[] parts = address.split("[?]until=");
            String result = fetchOnce(parts[0]);
            for (int i = 0; i < 100 && parts.length > 1 && !result.equals(parts[1]); i++) {
                Thread.sleep(100);
                result = fetchOnce(parts[0]);
            }
            System.out.println("fetch." + parts[0] + "=" + result);
            System.out.flush();
        }
    }

    static String fetchOnce(String address) {
        try {
            if (address.startsWith("tcp:")) {
                java.net.URI uri = new java.net.URI(address);
                try (java.net.Socket s = new java.net.Socket(uri.getHost(), uri.getPort())) {
                    s.setSoTimeout(5000);
                    s.getOutputStream().write(1);
                    return "" + s.getInputStream().read();
                }
            }
            java.net.URLConnection c = new java.net.URI(address).toURL().openConnection();
            if (c instanceof java.net.HttpURLConnection) return "" + ((java.net.HttpURLConnection) c).getResponseCode();
            c.getInputStream().close();
            return "ok";
        } catch (Exception e) {
            return "failed";
        }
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
            // As a mod would log it; the launcher reads refusals from it.
            System.err.println(e);
            result = "denied";
        }
        System.out.println("probe.tcp=" + result);
        try (java.net.DatagramSocket d = new java.net.DatagramSocket()) {
            byte[] b = "x".getBytes();
            d.send(new java.net.DatagramPacket(b, b.length,
                new java.net.InetSocketAddress("127.0.0.1", Integer.parseInt(System.getProperty("ferrite.probe.port")))));
            result = "ok";
        } catch (Exception e) {
            System.err.println(e);
            result = "denied";
        }
        System.out.println("probe.udp=" + result);
        String lookup = System.getProperty("ferrite.probe.lookup");
        if (lookup != null) {
            for (String name : lookup.split(",")) {
                try {
                    result = java.net.InetAddress.getByName(name).getHostAddress();
                } catch (Exception e) {
                    result = "unknown";
                }
                System.out.println("probe.lookup." + name + "=" + result);
            }
        }
        System.out.println("probe.keychain=" + tryKeychain());
    }

    // What a hostile mod would do: ask the keychain for the account's token
    // over the D-Bus session bus, whose address it knows or guesses.
    static String tryKeychain() {
        try {
            ProcessBuilder b = new ProcessBuilder("secret-tool", "lookup", "service", "ferrite",
                "username", System.getProperty("ferrite.probe.secretName"));
            b.environment().put("DBUS_SESSION_BUS_ADDRESS", System.getProperty("ferrite.probe.bus"));
            Process p = b.redirectErrorStream(false).start();
            p.getErrorStream().close();
            String token = new String(p.getInputStream().readAllBytes());
            p.waitFor();
            return token.isEmpty() ? "denied" : "ok";
        } catch (Exception e) {
            return "failed: " + e;
        }
    }

    static String tryWrite(Path p) {
        try {
            Files.write(p, "x".getBytes());
            return "ok";
        } catch (Exception e) {
            System.err.println(e);
            return "denied";
        }
    }

    static String tryRead(Path p) {
        try {
            Files.readAllBytes(p);
            return "ok";
        } catch (Exception e) {
            System.err.println(e);
            return "denied";
        }
    }
}
