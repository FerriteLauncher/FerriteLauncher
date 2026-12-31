import static org.lwjgl.glfw.GLFW.*;
import org.lwjgl.system.*;
import org.lwjgl.glfw.*;

/** TEMPORARY: the calls of Minecraft around its menus. */
public class Glfw {
    static long w;
    static String at() {
        double[] x = new double[1], y = new double[1];
        glfwGetCursorPos(w, x, y);
        return (int) x[0] + "," + (int) y[0];
    }
    static void poll(int n) throws Exception { for (int i = 0; i < n; i++) { glfwPollEvents(); Thread.sleep(10); } }
    public static void main(String[] a) throws Exception {
        boolean raw = Boolean.parseBoolean(a[0]);
        GLFWErrorCallback.createPrint(System.out).set();
        if (!glfwInit()) throw new Error("init");
        glfwWindowHint(GLFW_CLIENT_API, GLFW_NO_API);
        w = glfwCreateWindow(600, 400, "probe", 0, 0);
        glfwFocusWindow(w);
        poll(50);
        System.out.println("focused=" + (glfwGetWindowAttrib(w, GLFW_FOCUSED) == GLFW_TRUE));
        glfwSetCursorPos(w, 100, 100);
        poll(5);
        System.out.println("put at 100,100: " + at());
        if (raw) glfwSetInputMode(w, GLFW_RAW_MOUSE_MOTION, GLFW_TRUE);
        // In the game: the view turns.
        glfwSetCursorPos(w, 300, 200);
        glfwSetInputMode(w, GLFW_CURSOR, GLFW_CURSOR_DISABLED);
        poll(5);
        String before = at();
        SharedLibrary u = Library.loadNative(Glfw.class, "org.lwjgl", "user32");
        long f = u.getFunctionAddress("mouse_event");
        for (int i = 0; i < 20; i++) { JNI.callPV(1, 5, 0, 0, 0L, f); poll(2); }
        System.out.println("20 moves of 5 to the right in the game: from " + before + " to " + at());
        // A menu opens, as Minecraft does it.
        glfwSetCursorPos(w, 300, 200);
        glfwSetInputMode(w, GLFW_CURSOR, GLFW_CURSOR_NORMAL);
        glfwSetCursorPos(w, 300, 200);
        poll(5);
        System.out.println("put in the middle 300,200: " + at());
        for (int i = 0; i < 5; i++) { JNI.callPV(1, 5, 0, 0, 0L, f); poll(2); }
        String moved = at();
        glfwSetCursorPos(w, 300, 200);
        poll(5);
        System.out.println("moved to " + moved + ", a mod puts it back: " + at());
        glfwTerminate();
    }
}
