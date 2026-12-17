package net.fabricmc.loader.impl.launch.knot;

// Stand-in for Fabric's launcher entry point: reports, then starts the game.
public class KnotClient {
    public static void main(String[] args) throws Exception {
        System.out.println("FAKE-FABRIC started, mcEmu=" + System.getProperty("FabricMcEmu").trim());
        net.minecraft.client.main.Main.main(args);
    }
}
