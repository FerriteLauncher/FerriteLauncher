import org.apache.logging.log4j.*;
public class LogTest {
  public static void main(String[] a) throws Exception {
    Logger l = LogManager.getLogger("net.minecraft.client.Minecraft");
    System.out.println("plain line before");
    l.info("Setting user: Player");
    l.warn("two\nlines <with> & \"tags\"");
    l.info("cdata end ]]> inside ]]> twice");
    l.info("cdata start <![CDATA[ and </log4j:Message> </log4j:Event> text");
    l.info("");
    l.info("trailing newline\n");
    l.info("\ttab indented\n\n  blank between");
    l.info("windows\r\nline");
    l.info("日本語 \u00a7aGreen \u001b[31mred\u001b[0m");
    l.error("Oh no", new RuntimeException("outer <x> ]]> y", new IllegalStateException("inner\nsecond line")));
    l.error("no message", new RuntimeException());
    l.info(MarkerManager.getMarker("M1"), "with marker");
    LogManager.getLogger("").info("nameless logger");
    System.err.println("to stderr");
    Thread t = new Thread(() -> l.fatal("from odd thread"), "Render \"thread\" <1> & 'x'"); t.start(); t.join();
    l.log(Level.forName("CUSTOM", 350), "custom level");
    System.out.println("plain line after");
  }
}
