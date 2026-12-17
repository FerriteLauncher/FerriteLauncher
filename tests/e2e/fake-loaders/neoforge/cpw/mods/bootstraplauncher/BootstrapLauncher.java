package cpw.mods.bootstraplauncher;

import java.io.File;
import java.nio.file.*;
import java.util.*;

// Stand-in for NeoForge's launcher entry point. It checks what the real one
// relies on (the patched client jar produced by the installer, the
// library directory, and the vanilla jar named after the version so that
// the ignore list matches it), then starts the game.
public class BootstrapLauncher {
    public static void main(String[] args) throws Exception {
        String libs = System.getProperty("libraryDirectory");
        Path patched = Paths.get(libs, "net/neoforged/neoforge/99.0.1/neoforge-99.0.1-client.jar");
        System.out.println("FAKE-NEOFORGE started");
        System.out.println("patched.present=" + Files.isRegularFile(patched));
        String ignore = System.getProperty("ignoreList");
        boolean ignored = false;
        for (String entry : System.getProperty("java.class.path").split(File.pathSeparator)) {
            String name = Paths.get(entry).getFileName().toString();
            for (String prefix : ignore.split(",")) {
                if (name.equals(prefix) && name.startsWith("neoforge-99.0.1")) ignored = true;
            }
        }
        System.out.println("vanilla.jar.ignored=" + ignored);
        List<String> rest = new ArrayList<>();
        for (int i = 0; i < args.length; i++) {
            if (args[i].equals("--launchTarget")) {
                System.out.println("launchTarget=" + args[++i]);
                continue;
            }
            rest.add(args[i]);
        }
        net.minecraft.client.main.Main.main(rest.toArray(new String[0]));
    }
}
