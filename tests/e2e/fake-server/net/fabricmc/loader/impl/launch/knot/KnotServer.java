package net.fabricmc.loader.impl.launch.knot;

import java.io.File;
import java.lang.reflect.Method;
import java.net.URL;
import java.net.URLClassLoader;
import java.util.jar.JarFile;

/**
 * Stands in for Fabric Loader's server entry point: it finds the game jar
 * through fabric.gameJarPath, as the real loader does, and starts it.
 */
public class KnotServer {
    public static void main(String[] args) throws Exception {
        String path = System.getProperty("fabric.gameJarPath");
        if (path == null || !new File(path).isFile()) {
            System.err.println("Fabric (fake): no game jar at fabric.gameJarPath=" + path);
            System.exit(2);
        }
        System.out.println("Fabric (fake): loading the game from " + path);
        String main;
        try (JarFile jar = new JarFile(path)) {
            main = jar.getManifest().getMainAttributes().getValue("Main-Class");
        }
        URLClassLoader loader = new URLClassLoader(new URL[] {new File(path).toURI().toURL()},
                KnotServer.class.getClassLoader());
        Method m = loader.loadClass(main).getMethod("main", String[].class);
        m.invoke(null, (Object) args);
    }
}
