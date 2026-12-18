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
        Map<String, String> a = new HashMap<>();
        for (int i = 0; i + 1 < args.length; i += 2) a.put(args[i], args[i + 1]);
        Path natives = Paths.get(System.getProperty("java.library.path"), "libfake.so");
        System.out.println("natives.present=" + Files.exists(natives));
        Path index = Paths.get(a.get("--assetsDir"), "indexes", a.get("--assetIndex") + ".json");
        System.out.println("assetIndex.present=" + Files.exists(index));
        System.out.println("cwd=" + Paths.get("").toAbsolutePath());
        System.err.println("FAKE-GAME stderr line");
    }
}
