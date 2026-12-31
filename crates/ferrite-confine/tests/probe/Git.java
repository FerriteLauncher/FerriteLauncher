import java.io.*;
import java.nio.file.*;
import java.nio.file.attribute.*;
import java.util.*;
import java.util.stream.*;
import org.eclipse.jgit.api.*;
import org.eclipse.jgit.transport.RefSpec;

/** What Skyblocker does with its item-repo. */
public class Git {
    public static void main(String[] a) throws Exception {
        File dir = new File("config/skyblocker/item-repo");
        long begun = System.nanoTime();
        if (!dir.exists()) {
            org.eclipse.jgit.api.Git.cloneRepository().setURI("https://github.com/NotEnoughUpdates/NotEnoughUpdates-REPO.git")
                .setDirectory(dir).setBranchesToClone(Collections.singletonList("refs/heads/master")).setBranch("refs/heads/master").setDepth(1).call().close();
            System.out.println("cloned");
        } else {
            try (org.eclipse.jgit.api.Git g = org.eclipse.jgit.api.Git.open(dir)) {
                g.stashCreate().call();
                g.fetch().setRefSpecs("refs/heads/master").setThin(false).setDepth(1).call();
                g.reset().setRef("FETCH_HEAD").setMode(ResetCommand.ResetType.HARD).call();
                System.out.println("fetched, clean " + g.status().call().isClean());
            }
        }
        System.out.println("took " + (System.nanoTime() - begun) / 1000000 + " ms");
        int n = 0, bad = 0;
        List<Path> all;
        try (Stream<Path> s = Files.walk(dir.toPath())) { all = s.collect(Collectors.toList()); }
        for (Path p : all) {
            n++;
            try {
                if (Files.isDirectory(p)) { try (Stream<Path> s = Files.list(p)) { s.count(); } }
                else Files.readAllBytes(p);
                if (!Files.isReadable(p)) throw new IOException("not readable");
            } catch (Exception e) { if (bad++ < 10) System.out.println("BAD " + e); }
        }
        System.out.println("files " + n + " bad " + bad);
        Thread.sleep(3000);
    }
}
