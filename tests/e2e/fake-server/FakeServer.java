import java.io.BufferedReader;
import java.io.File;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.List;

/**
 * Stands in for Minecraft's dedicated server in the end-to-end tests: it
 * stops at the EULA like the real one, lists its mods folder, writes a
 * server.properties and a log, answers console commands until `stop`, and
 * saves its "world" (a count of saves) when it stops.
 */
public class FakeServer {
    public static void main(String[] args) throws Exception {
        System.out.println("[Server thread/INFO]: Starting minecraft server version fake (args: "
                + String.join(" ", args) + ")");
        System.out.println("[Server thread/INFO]: Max memory " + (Runtime.getRuntime().maxMemory() >> 20) + " MiB");
        Path eula = Paths.get("eula.txt");
        boolean agreed = Files.exists(eula)
                && Files.readAllLines(eula).stream().anyMatch(l -> l.trim().equals("eula=true"));
        if (!agreed) {
            if (!Files.exists(eula)) {
                Files.write(eula, List.of("#fake server", "eula=false"));
            }
            System.out.println("[Server thread/INFO]: You need to agree to the EULA in order to run the server. Go to eula.txt for more info.");
            return;
        }
        String[] mods = new File("mods").list();
        if (mods == null) {
            mods = new String[0];
        }
        Arrays.sort(mods);
        System.out.println("[Server thread/INFO]: Mods: " + String.join(", ", mods));
        Path props = Paths.get("server.properties");
        if (!Files.exists(props)) {
            Files.write(props, List.of("#Minecraft server properties", "motd=A Minecraft Server", "server-port=25565"));
        }
        Files.createDirectories(Paths.get("logs"));
        Files.write(Paths.get("logs", "latest.log"), List.of("started"));
        System.out.println("[Server thread/INFO]: Done (0.042s)! For help, type \"help\"");
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        String line;
        while ((line = in.readLine()) != null) {
            line = line.trim();
            if (line.equals("stop")) {
                System.out.println("[Server thread/INFO]: Stopping the server");
                System.out.println("[Server thread/INFO]: Saving worlds");
                Path level = Paths.get("world", "level.dat");
                Files.createDirectories(level.getParent());
                int saves = Files.exists(level) ? Integer.parseInt(Files.readString(level).trim()) : 0;
                Files.writeString(level, (saves + 1) + "\n");
                System.exit(0);
            } else if (line.equals("list")) {
                System.out.println("[Server thread/INFO]: There are 0 of a max of 20 players online:");
            } else if (line.startsWith("probe ")) {
                probe(Paths.get(line.substring("probe ".length())));
            } else {
                System.out.println("[Server thread/INFO]: Unknown or incomplete command: " + line);
            }
        }
    }

    /** What a mod in the server could do: read a file outside, and listen. */
    static void probe(Path secret) {
        String read = "ok";
        try {
            Files.readAllBytes(secret);
        } catch (Exception e) {
            read = "denied";
        }
        String listen = "ok";
        try (java.net.ServerSocket s = new java.net.ServerSocket(0)) {
            new java.net.Socket("127.0.0.1", s.getLocalPort()).close();
        } catch (Exception e) {
            listen = "denied";
        }
        System.out.println("probe.secretRead=" + read + " probe.listen=" + listen);
    }
}
