package ferrite;

import java.io.IOException;
import java.lang.instrument.Instrumentation;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.nio.file.FileStore;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.attribute.AclFileAttributeView;
import java.nio.file.attribute.BasicFileAttributeView;
import java.nio.file.attribute.BasicFileAttributes;
import java.nio.file.attribute.DosFileAttributeView;
import java.nio.file.attribute.FileAttributeView;
import java.nio.file.attribute.FileOwnerAttributeView;
import java.nio.file.attribute.FileStoreAttributeView;
import java.nio.file.attribute.UserDefinedFileAttributeView;
import java.util.Collections;
import java.util.function.Function;

/**
 * Answers {@code Files.getFileStore} where the sandbox of Windows refuses to
 * let the game look at the drive itself: with what Windows tells of the drive
 * when it is asked about a folder on it that the game may use. Any program in
 * the sandbox can ask that; Java's own answer needs the drive's root.
 *
 * <p>Java's own class, as {@link SandboxedFiles} changes it, makes one of
 * these by its name.
 */
public final class Drives implements Function<Path, FileStore> {
    /** Java's own way to ask Windows. */
    private static Class<?> windows;

    /** Let this class use that, which newer Javas keep to themselves. */
    static void open(Instrumentation java) throws ReflectiveOperationException {
        Class<?> type = Class.forName("sun.nio.fs.WindowsNativeDispatcher");
        for (Method method : Instrumentation.class.getMethods()) {
            // Since Java 9, which has modules.
            if (method.getName().equals("redefineModule")) {
                Method module = Class.class.getMethod("getModule");
                method.invoke(java, module.invoke(type),
                        Collections.emptySet(), Collections.emptyMap(),
                        Collections.singletonMap("sun.nio.fs",
                                Collections.singleton(module.invoke(Drives.class))),
                        Collections.emptySet(), Collections.emptyMap());
            }
        }
        windows = type;
    }

    /** Fails for a path that the game may not use. */
    @Override
    public FileStore apply(Path path) {
        Path full = path.toAbsolutePath();
        try {
            boolean isFolder = Files.readAttributes(full, BasicFileAttributes.class).isDirectory();
            Drive drive = new Drive((isFolder ? full : full.getParent()).toString());
            drive.getTotalSpace();
            return drive;
        } catch (IOException e) {
            throw new IllegalStateException(e);
        }
    }

    static Object ask(String what, String path) throws IOException {
        try {
            Method method = windows.getDeclaredMethod(what, String.class);
            method.setAccessible(true);
            return method.invoke(null, path);
        } catch (InvocationTargetException e) {
            throw new IOException(what + " of " + path, e.getCause());
        } catch (ReflectiveOperationException | RuntimeException e) {
            throw new IOException(what, e);
        }
    }
}

/** The drive that a folder is on. */
final class Drive extends FileStore {
    private static final int REMOVABLE = 2;
    private static final int CDROM = 5;

    private final String folder;
    private final String root;
    private final int kind;

    Drive(String folder) throws IOException {
        this.folder = folder;
        root = (String) Drives.ask("GetVolumePathName", folder);
        kind = (Integer) Drives.ask("GetDriveType", root);
    }

    private long space(String what, String part) throws IOException {
        Object space = Drives.ask(what, folder);
        try {
            Field field = space.getClass().getDeclaredField(part);
            field.setAccessible(true);
            long bytes = field.getLong(space);
            return bytes >= 0 ? bytes : Long.MAX_VALUE;
        } catch (ReflectiveOperationException | RuntimeException e) {
            throw new IOException(what, e);
        }
    }

    @Override
    public long getTotalSpace() throws IOException {
        return space("GetDiskFreeSpaceEx", "totalNumberOfBytes");
    }

    @Override
    public long getUsableSpace() throws IOException {
        return space("GetDiskFreeSpaceEx", "freeBytesAvailable");
    }

    @Override
    public long getUnallocatedSpace() throws IOException {
        // As Java's own.
        return getUsableSpace();
    }

    /** Overrides one that Java has since version 10. */
    public long getBlockSize() throws IOException {
        return space("GetDiskFreeSpace", "bytesPerSector");
    }

    /** The label. Windows tells it only of the root. */
    @Override
    public String name() {
        return "";
    }

    /** NTFS or ReFS, which Windows tells only of the root. */
    @Override
    public String type() {
        return "";
    }

    /** As far as is known; {@code Files.isWritable} does not ask either. */
    @Override
    public boolean isReadOnly() {
        return false;
    }

    /** A drive that refuses something has all of them. */
    @Override
    public boolean supportsFileAttributeView(Class<? extends FileAttributeView> type) {
        return type == BasicFileAttributeView.class
                || type == DosFileAttributeView.class
                || type == AclFileAttributeView.class
                || type == FileOwnerAttributeView.class
                || type == UserDefinedFileAttributeView.class;
    }

    @Override
    public boolean supportsFileAttributeView(String name) {
        switch (name) {
            case "basic":
            case "dos":
            case "acl":
            case "owner":
            case "user":
                return true;
            default:
                return false;
        }
    }

    @Override
    public <V extends FileStoreAttributeView> V getFileStoreAttributeView(Class<V> type) {
        if (type == null) {
            throw new NullPointerException();
        }
        return null;
    }

    @Override
    public Object getAttribute(String attribute) throws IOException {
        switch (attribute) {
            case "totalSpace":
                return getTotalSpace();
            case "usableSpace":
                return getUsableSpace();
            case "unallocatedSpace":
                return getUnallocatedSpace();
            case "bytesPerSector":
                return getBlockSize();
            case "volume:isRemovable":
                return kind == REMOVABLE;
            case "volume:isCdrom":
                return kind == CDROM;
            case "volume:vsn":
                // The serial number, which Windows tells only of the root.
                // JGit asks for it, and goes on with the name without it.
                return null;
            default:
                throw new UnsupportedOperationException("'" + attribute + "' not recognized");
        }
    }

    @Override
    public boolean equals(Object other) {
        return other instanceof Drive && root.equalsIgnoreCase(((Drive) other).root);
    }

    @Override
    public int hashCode() {
        return root.toLowerCase(java.util.Locale.ROOT).hashCode();
    }

    @Override
    public String toString() {
        return "(" + root.substring(0, root.length() - 1) + ")";
    }
}
