package ferrite;

import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.nio.ByteBuffer;
import java.security.ProtectionDomain;

/**
 * Lets Java use the game's own files in the sandbox of Windows.
 *
 * <p>Some of Java's methods look at more than the file that they are about:
 * at each folder above it, or at the drive that it is on. The sandbox keeps
 * the game from looking at {@code C:\} and {@code C:\Users}, so these methods
 * fail there, also for the files that the game may use. Mod loaders ask for
 * the real path of every library, and the game itself makes temporary files.
 *
 * <p>This Java agent puts a {@code catch} into these methods of Java's own,
 * which goes on without what was refused (see {@link Change#ALL}). The game
 * can open no more than without it.
 *
 * <p>{@code compile.sh} makes {@code sandboxed-files.jar} from this.
 */
public final class SandboxedFiles implements ClassFileTransformer {
    private SandboxedFiles() {}

    public static void premain(String argument, Instrumentation java) {
        SandboxedFiles agent = new SandboxedFiles();
        try {
            Drives.open(java);
        } catch (Throwable e) {
            System.err.println(FAILED + "the drive: " + e);
        }
        java.addTransformer(agent, true);
        for (Change change : Change.ALL) {
            try {
                Class<?> type = Class.forName(change.type.replace('/', '.'), false, null);
                java.retransformClasses(type);
            } catch (Throwable e) {
                failed(change, e);
            }
        }
        java.removeTransformer(agent);
    }

    @Override
    public byte[] transform(
            ClassLoader loader, String name, Class<?> old, ProtectionDomain domain, byte[] bytes) {
        byte[] changed = null;
        for (Change change : Change.ALL) {
            if (change.type.equals(name)) {
                try {
                    byte[] with = new Changer(changed == null ? bytes : changed).with(change);
                    changed = with == null ? changed : with;
                } catch (IOException | RuntimeException e) {
                    // Nobody hears of what is thrown here.
                    failed(change, e);
                }
            }
        }
        return changed;
    }

    /** The game may still start. */
    private static void failed(Change change, Throwable why) {
        System.err.println(FAILED + change.type + "." + change.method + ": " + why);
    }

    private static final String FAILED = "Ferrite could not prepare this Java for the sandbox: ";
}

/** A {@code catch} for a method. */
abstract class Change {
    private static final String REFUSED = "java/nio/file/AccessDeniedException";
    private static final String PATH = "sun/nio/fs/WindowsPath";
    private static final String STORE = "sun/nio/fs/WindowsFileStore";
    private static final String PROVIDER = "sun/nio/fs/WindowsFileSystemProvider";

    static final Change[] ALL = {
        // Path.toRealPath: looks up each name of the path in the folder above
        // it. If the file itself can be looked at, the answer is that of
        // File.getCanonicalPath, which leaves the names as they are where it
        // may not look them up. A file that cannot be is refused as before:
        //
        //     catch (AccessDeniedException refused) {
        //         try {
        //             WindowsFileAttributes.get(path, followLinks);
        //             return new File(path.toString()).getCanonicalPath();
        //         } catch (Throwable e) {
        //             throw refused;
        //         }
        //     }
        new Change("sun/nio/fs/WindowsLinkSupport", "getRealPath",
                "(L" + PATH + ";Z)Ljava/lang/String;", REFUSED, PATH, Changer.INT) {
            @Override
            void write(Handler to) throws IOException {
                to.writeByte(0x4d); // astore_2: refused
                int from = to.size();
                to.writeByte(0x2a); // aload_0: path
                to.writeByte(0x1b); // iload_1: followLinks
                to.call(0xb8, "sun/nio/fs/WindowsFileAttributes", "get",
                        "(L" + PATH + ";Z)Lsun/nio/fs/WindowsFileAttributes;");
                to.writeByte(0x57); // pop
                to.writeByte(0xbb); // new
                to.writeShort(to.constants.type("java/io/File"));
                to.writeByte(0x59); // dup
                to.writeByte(0x2a); // aload_0
                to.call(0xb6, PATH, "toString", "()Ljava/lang/String;");
                to.call(0xb7, "java/io/File", "<init>", "(Ljava/lang/String;)V");
                to.call(0xb6, "java/io/File", "getCanonicalPath", "()Ljava/lang/String;");
                to.writeByte(0xb0); // areturn
                to.catchAll(from, PATH, Changer.INT, REFUSED);
                to.writeByte(0x57); // pop
                to.writeByte(0x2c); // aload_2
                to.writeByte(0xbf); // athrow
            }
        },
        // File.createTempFile: asks the drive how long a name can be, except
        // in Java 8, which has no such method. It is 255 letters on every
        // file system that Windows can be installed on:
        //
        //     catch (IOException e) {
        //         return 255;
        //     }
        new Change("java/io/WinNTFileSystem", "getNameMax",
                "(Ljava/lang/String;)I", "java/io/IOException",
                "java/io/WinNTFileSystem", "java/lang/String") {
            @Override
            void write(Handler to) throws IOException {
                to.writeByte(0x57); // pop
                to.writeByte(0x11); // sipush
                to.writeShort(255);
                to.writeByte(0xac); // ireturn
            }
        },
        // Files.isWritable: has found that the file can be written, and asks
        // whether the drive can be:
        //
        //     try {
        //         ... WindowsFileStore.create(file).isReadOnly() ...
        //     } catch (AccessDeniedException e) {
        //         return;
        //     }
        new Change(PROVIDER, "checkAccess",
                "(Ljava/nio/file/Path;[Ljava/nio/file/AccessMode;)V", REFUSED,
                PROVIDER, "java/nio/file/Path", "[Ljava/nio/file/AccessMode;") {
            @Override
            int[] around(Changer in, byte[] code) throws IOException {
                int create = in.method(STORE, "create");
                int isReadOnly = in.method(STORE, "isReadOnly");
                for (int at = 0; at + 6 <= code.length; at++) {
                    ByteBuffer calls = ByteBuffer.wrap(code, at, 6);
                    if (calls.get() == (byte) 0xb8 && calls.getShort() == (short) create
                            && calls.get() == (byte) 0xb6
                            && calls.getShort() == (short) isReadOnly) {
                        return new int[] {at, at + 6};
                    }
                }
                throw new IOException("the drive is not asked");
            }

            @Override
            void write(Handler to) throws IOException {
                to.writeByte(0x57); // pop
                to.writeByte(0xb1); // return
            }
        },
        // Files.getFileStore: asks the root of the drive what kind of drive it
        // is. Drives asks about the file's folder instead:
        //
        //     catch (AccessDeniedException refused) {
        //         try {
        //             Class<?> drives = ClassLoader.getSystemClassLoader()
        //                     .loadClass("ferrite.Drives");
        //             return (FileStore) ((Function) drives.newInstance()).apply(path);
        //         } catch (Throwable e) {
        //             throw refused;
        //         }
        //     }
        new Change(PROVIDER, "getFileStore",
                "(Ljava/nio/file/Path;)Ljava/nio/file/FileStore;", REFUSED,
                PROVIDER, "java/nio/file/Path") {
            @Override
            void write(Handler to) throws IOException {
                to.writeByte(0x4d); // astore_2: refused
                int from = to.size();
                to.call(0xb8, "java/lang/ClassLoader", "getSystemClassLoader",
                        "()Ljava/lang/ClassLoader;");
                to.writeByte(0x13); // ldc_w
                to.writeShort(to.constants.string("ferrite.Drives"));
                to.call(0xb6, "java/lang/ClassLoader", "loadClass",
                        "(Ljava/lang/String;)Ljava/lang/Class;");
                to.call(0xb6, "java/lang/Class", "newInstance", "()Ljava/lang/Object;");
                to.writeByte(0x2b); // aload_1: path
                to.call(0xb9, "java/util/function/Function", "apply",
                        "(Ljava/lang/Object;)Ljava/lang/Object;");
                to.writeByte(2); // the function and what it is given
                to.writeByte(0);
                to.writeByte(0xc0); // checkcast
                to.writeShort(to.constants.type("java/nio/file/FileStore"));
                to.writeByte(0xb0); // areturn
                to.catchAll(from, PROVIDER, "java/nio/file/Path", REFUSED);
                to.writeByte(0x57); // pop
                to.writeByte(0x2c); // aload_2
                to.writeByte(0xbf); // athrow
            }
        },
    };

    final String type;
    final String method;
    final String arguments;
    /** What is caught. */
    final String caught;
    /** What the method's variables hold wherever that is thrown. */
    final String[] variables;

    Change(String type, String method, String arguments, String caught, String... variables) {
        this.type = type;
        this.method = method;
        this.arguments = arguments;
        this.caught = caught;
        this.variables = variables;
    }

    /** What the {@code catch} is around, from and to: the whole method. */
    int[] around(Changer in, byte[] code) throws IOException {
        return new int[] {0, code.length};
    }

    /** Write what is done then. */
    abstract void write(Handler to) throws IOException;
}

/** Bytes to put together, as a class file has them. */
class Bytes extends DataOutputStream {
    Bytes() {
        super(new ByteArrayOutputStream());
    }

    byte[] bytes() {
        return ((ByteArrayOutputStream) out).toByteArray();
    }
}

/** The code after a method's own, with where it is entered. */
final class Handler extends Bytes {
    final Constants constants;
    private final int start;
    private int last;
    /** Entries for the tables of the method. */
    final Bytes caught = new Bytes();
    final Bytes frames = new Bytes();
    int entries;

    /** {@code last} is where the method's own last frame is, or -1. */
    Handler(Constants constants, int start, int last) {
        this.constants = constants;
        this.start = start;
        this.last = last;
    }

    /** One of the calls, by its instruction. */
    void call(int instruction, String type, String name, String arguments) throws IOException {
        writeByte(instruction);
        boolean ofInterface = instruction == 0xb9;
        writeShort(constants.method(ofInterface, type, name, arguments));
    }

    /** Go on here after anything thrown since {@code from}. */
    void catchAll(int from, String... variables) throws IOException {
        enter(start + from, start + size(), 0, "java/lang/Throwable", variables);
    }

    void enter(int from, int to, int type, String thrown, String... variables)
            throws IOException {
        int here = start + size();
        caught.writeShort(from);
        caught.writeShort(to);
        caught.writeShort(here);
        caught.writeShort(type);
        frames.writeByte(255); // a whole frame
        frames.writeShort(here - last - 1);
        frames.writeShort(variables.length);
        for (String variable : variables) {
            hold(variable);
        }
        frames.writeShort(1);
        hold(thrown);
        last = here;
        entries++;
    }

    private void hold(String type) throws IOException {
        if (type.equals(Changer.INT)) {
            frames.writeByte(1);
        } else {
            frames.writeByte(7);
            frames.writeShort(constants.type(type));
        }
    }
}

/** Constants to add to a class. */
final class Constants extends Bytes {
    int next;

    Constants(int next) {
        this.next = next;
    }

    int text(String text) throws IOException {
        writeByte(1);
        writeUTF(text);
        return next++;
    }

    int type(String name) throws IOException {
        return ofText(7, name);
    }

    int string(String value) throws IOException {
        return ofText(8, value);
    }

    private int ofText(int kind, String value) throws IOException {
        int text = text(value);
        writeByte(kind);
        writeShort(text);
        return next++;
    }

    int method(boolean ofInterface, String type, String name, String arguments)
            throws IOException {
        int owner = type(type);
        int texts = text(name);
        text(arguments);
        writeByte(12);
        writeShort(texts);
        writeShort(texts + 1);
        writeByte(ofInterface ? 11 : 10);
        writeShort(owner);
        writeShort(next);
        next += 2;
        return next - 1;
    }
}

/** Reads a class file, and writes it with a change. */
final class Changer {
    static final String INT = "int";

    private final byte[] bytes;
    private final ByteBuffer in;
    /** Where each constant is. */
    private final int[] constants;
    private final int endOfConstants;

    Changer(byte[] bytes) throws IOException {
        this.bytes = bytes;
        in = ByteBuffer.wrap(bytes);
        in.position(8);
        constants = new int[number()];
        for (int i = 1; i < constants.length; i++) {
            constants[i] = in.position();
            int tag = in.get();
            switch (tag) {
                case 1: // text
                    skip(number());
                    break;
                case 5: // long
                case 6: // double
                    skip(8);
                    // These take two places.
                    i++;
                    break;
                case 7: // type
                case 8: // String
                case 16: // MethodType
                case 19: // module
                case 20: // package
                    skip(2);
                    break;
                case 15: // MethodHandle
                    skip(3);
                    break;
                case 3: // int
                case 4: // float
                case 9: // field
                case 10: // method
                case 11: // method of an interface
                case 12: // name and type
                case 17: // Dynamic
                case 18: // InvokeDynamic
                    skip(4);
                    break;
                default:
                    throw new IOException("unknown constant " + tag);
            }
        }
        endOfConstants = in.position();
    }

    private int number() {
        return in.getShort() & 0xffff;
    }

    private void skip(int count) {
        in.position(in.position() + count);
    }

    private void skipAttributes() {
        for (int count = number(); count > 0; count--) {
            skip(2);
            skip(in.getInt());
        }
    }

    /** One of the two numbers of a constant. */
    private int part(int constant, int part) {
        return in.getShort(constants[constant] + 1 + 2 * part) & 0xffff;
    }

    private boolean isText(int constant, String text) throws IOException {
        int at = constants[constant];
        int length = part(constant, 0);
        return bytes[at] == 1 && new String(bytes, at + 3, length, "UTF-8").equals(text);
    }

    /** The constant of a method that this class calls. */
    int method(String type, String name) throws IOException {
        for (int i = 1; i < constants.length; i++) {
            if (constants[i] != 0 && bytes[constants[i]] == 10
                    && isText(part(part(i, 0), 0), type)
                    && isText(part(part(i, 1), 0), name)) {
                return i;
            }
        }
        throw new IOException("no call of " + type + "." + name);
    }

    /** The class with {@code change}, or null if it has no such method. */
    byte[] with(Change change) throws IOException {
        in.position(endOfConstants);
        // The access, the name and what is above it; the interfaces; the fields.
        skip(6);
        skip(2 * number());
        for (int fields = number(); fields > 0; fields--) {
            skip(6);
            skipAttributes();
        }
        for (int methods = number(); methods > 0; methods--) {
            skip(2);
            if (!isText(number(), change.method) | !isText(number(), change.arguments)) {
                skipAttributes();
                continue;
            }
            for (int attributes = number(); attributes > 0; attributes--) {
                if (!isText(number(), "Code")) {
                    skip(in.getInt());
                    continue;
                }
                int start = in.position();
                int end = start + 4 + in.getInt();
                Constants added = new Constants(constants.length);
                byte[] body = body(change, added, end);
                Bytes out = new Bytes();
                out.write(bytes, 0, 8);
                out.writeShort(added.next);
                out.write(bytes, 10, endOfConstants - 10);
                out.write(added.bytes());
                out.write(bytes, endOfConstants, start - endOfConstants);
                out.writeInt(body.length);
                out.write(body);
                out.write(bytes, end, bytes.length - end);
                return out.bytes();
            }
        }
        return null;
    }

    /** The method's code and its tables, which end at {@code end}. */
    private byte[] body(Change change, Constants added, int end) throws IOException {
        Bytes out = new Bytes();
        // What the added code needs of the stack and of variables at most.
        out.writeShort(Math.max(number(), 3));
        out.writeShort(Math.max(number(), 3));
        byte[] code = new byte[in.getInt()];
        in.get(code);
        byte[] caught = new byte[8 * number()];
        in.get(caught);

        Bytes attributes = new Bytes();
        int kept = number();
        int frames = 0;
        int last = -1;
        byte[] map = {};
        for (int count = kept; count > 0; count--) {
            int name = number();
            byte[] attribute = new byte[in.getInt()];
            in.get(attribute);
            if (isText(name, "StackMapTable")) {
                kept--;
                ByteBuffer table = ByteBuffer.wrap(attribute);
                frames = table.getShort() & 0xffff;
                for (int i = 0; i < frames; i++) {
                    last += skipFrame(table) + 1;
                }
                map = attribute;
            } else {
                attributes.writeShort(name);
                attributes.writeInt(attribute.length);
                attributes.write(attribute);
            }
        }
        if (in.position() != end) {
            throw new IOException("unknown code");
        }

        Handler handler = new Handler(added, code.length, last);
        int[] around = change.around(this, code);
        handler.enter(around[0], around[1], added.type(change.caught), change.caught,
                change.variables);
        change.write(handler);

        out.writeInt(code.length + handler.size());
        out.write(code);
        out.write(handler.bytes());
        // The method's own come first.
        out.writeShort(caught.length / 8 + handler.entries);
        out.write(caught);
        out.write(handler.caught.bytes());
        out.writeShort(kept + 1);
        out.write(attributes.bytes());
        out.writeShort(added.text("StackMapTable"));
        out.writeInt(2 + Math.max(map.length - 2, 0) + handler.frames.size());
        out.writeShort(frames + handler.entries);
        out.write(map, Math.min(2, map.length), Math.max(map.length - 2, 0));
        out.write(handler.frames.bytes());
        return out.bytes();
    }

    /** How far a frame is from the one before it, less one. */
    private static int skipFrame(ByteBuffer table) throws IOException {
        int kind = table.get() & 0xff;
        if (kind < 64) {
            return kind;
        }
        if (kind < 128) {
            skipTypes(table, 1);
            return kind - 64;
        }
        if (kind < 247) {
            throw new IOException("unknown frame " + kind);
        }
        int distance = table.getShort() & 0xffff;
        if (kind == 247) {
            skipTypes(table, 1);
        } else if (kind == 255) {
            skipTypes(table, table.getShort() & 0xffff);
            skipTypes(table, table.getShort() & 0xffff);
        } else if (kind > 251) {
            skipTypes(table, kind - 251);
        }
        return distance;
    }

    private static void skipTypes(ByteBuffer table, int count) {
        for (; count > 0; count--) {
            // An object, or one that is not made yet.
            if (table.get() >= 7) {
                table.getShort();
            }
        }
    }
}
