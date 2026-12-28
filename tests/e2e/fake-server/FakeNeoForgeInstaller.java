import java.io.File;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.List;

/**
 * Stands in for the NeoForge installer: with --installServer <dir> it
 * writes the argument file the server starts with, naming a copy of this jar
 * (which also holds FakeServer) in the server's folder as the class path.
 */
public class FakeNeoForgeInstaller {
    public static void main(String[] args) throws Exception {
        if (args.length != 2 || !args[0].equals("--installServer")) {
            System.err.println("usage: --installServer <dir>");
            System.exit(2);
        }
        Path dir = Paths.get(args[1]);
        Path self = new File(FakeNeoForgeInstaller.class.getProtectionDomain().getCodeSource()
                .getLocation().toURI()).toPath();
        Path argsFile = dir.resolve("libraries/net/neoforged/neoforge/21.1.77/unix_args.txt");
        Files.createDirectories(argsFile.getParent());
        System.out.println("Extracting the server files (fake)");
        String jar = "libraries/fake-server.jar";
        Files.copy(self, dir.resolve(jar), java.nio.file.StandardCopyOption.REPLACE_EXISTING);
        Files.write(argsFile, List.of("-cp " + jar + " FakeServer"));
        Files.write(dir.resolve("user_jvm_args.txt"), List.of("# Xmx and other arguments (fake)"));
        Files.write(dir.resolve("run.sh"), List.of("#!/bin/sh", "java @user_jvm_args.txt @" + "libraries/net/neoforged/neoforge/21.1.77/unix_args.txt \"$@\""));
        System.out.println("The server installed successfully");
    }
}
