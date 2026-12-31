import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.nio.file.attribute.*;
import java.util.*;
import java.util.stream.*;

public class Probe {
    static Object call(String name, String arg) {
        try {
            Method m = Class.forName("sun.nio.fs.WindowsNativeDispatcher").getDeclaredMethod(name, String.class);
            m.setAccessible(true);
            Object r = m.invoke(null, arg);
            if (r == null || r instanceof String || r instanceof Integer) return r;
            StringBuilder b = new StringBuilder();
            for (Field f : r.getClass().getDeclaredFields()) {
                f.setAccessible(true);
                b.append(f.getName()).append(' ').append(f.get(r)).append(", ");
            }
            return b;
        } catch (InvocationTargetException e) {
            Throwable t = e.getCause();
            try {
                Method m = t.getClass().getDeclaredMethod("lastError");
                m.setAccessible(true);
                return "ERROR " + m.invoke(t) + " " + t.getMessage();
            } catch (Exception x) { return "THROWN " + t; }
        } catch (Exception e) { return "THROWN " + e; }
    }

    static void store(Path p) {
        try {
            FileStore s = Files.getFileStore(p);
            System.out.println("STORE " + p + " -> " + s + " type " + s.type() + " name " + s.name() + " ro " + s.isReadOnly());
            System.out.println("  space " + s.getUsableSpace() + " " + s.getTotalSpace() + " " + s.getUnallocatedSpace());
            try { System.out.println("  block " + FileStore.class.getMethod("getBlockSize").invoke(s)); } catch (Throwable e) { System.out.println("  block " + e); }
            System.out.println("  vsn " + s.getAttribute("volume:vsn") + " acl " + s.supportsFileAttributeView("acl") + " user " + s.supportsFileAttributeView("user"));
        } catch (Throwable e) {
            System.out.println("STORE " + p + " -> " + e);
            StackTraceElement[] t = e.getStackTrace();
            for (int i = 0; i < Math.min(8, t.length); i++) System.out.println("    at " + t[i]);
        }
        File f = p.toFile();
        System.out.println("  File: usable " + f.getUsableSpace() + " total " + f.getTotalSpace());
    }

    public static void main(String[] a) throws Exception {
        System.out.println("== " + System.getProperty("java.version") + " in " + new File("").getAbsolutePath());
        String game = new File("").getAbsolutePath();
        String root = game.substring(0, 3);
        for (String s : new String[] {game, game + "\\", "\\\\?\\" + game, "\\\\?\\" + game + "\\", root, "\\\\?\\" + root,
                game.substring(0, game.lastIndexOf('\\')), ".", ".\\", a[0]}) {
            System.out.println("PATH " + s);
            for (String m : new String[] {"GetVolumePathName", "GetVolumeInformation", "GetDriveType", "GetDiskFreeSpaceEx", "GetDiskFreeSpace"})
                System.out.println("  " + m + ": " + call(m, s));
        }
        for (String p : new String[] {game, System.getProperty("java.io.tmpdir"), a[0], System.getProperty("java.home"), "C:\\Windows", "C:\\", a[1], a[1] + "\\missing", game + "\\missing"})
            store(Paths.get(p));
        try { System.out.println("STORES " + StreamSupport.stream(FileSystems.getDefault().getFileStores().spliterator(), false).collect(Collectors.toList())); } catch (Throwable e) { System.out.println("STORES " + e); }
        System.out.println("listRoots " + Arrays.toString(File.listRoots()));
    }
}
