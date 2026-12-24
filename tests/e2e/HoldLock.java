import java.nio.channels.FileChannel;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;

/** Holds the lock on a file as the game does on a world's session.lock, until it is stopped, or for a minute. */
class HoldLock {
    public static void main(String[] args) throws Exception {
        var file = FileChannel.open(Path.of(args[0]), StandardOpenOption.CREATE, StandardOpenOption.WRITE);
        if (file.tryLock() == null) throw new IllegalStateException("already locked");
        System.out.println("locked");
        Thread.sleep(60_000);
    }
}
