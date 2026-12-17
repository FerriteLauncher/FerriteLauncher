package com.example.patcher;

import java.nio.file.*;
import java.util.*;

// Stand-in for an installer processor: checks its inputs and writes the
// "patched" jar (a copy of the vanilla jar, so its SHA-1 is known).
public class Patcher {
    public static void main(String[] args) throws Exception {
        Map<String, String> a = new HashMap<>();
        for (int i = 0; i + 1 < args.length; i += 2) a.put(args[i], args[i + 1]);
        String patch = new String(Files.readAllBytes(Paths.get(a.get("--patch")))).trim();
        if (!patch.equals("binary-patches")) throw new IllegalStateException("bad patch file: " + patch);
        com.example.patcher.Dep.check();
        Path out = Paths.get(a.get("--output"));
        Files.createDirectories(out.getParent());
        Files.copy(Paths.get(a.get("--input")), out, StandardCopyOption.REPLACE_EXISTING);
        System.out.println("FAKE-PATCHER wrote " + out);
    }
}
