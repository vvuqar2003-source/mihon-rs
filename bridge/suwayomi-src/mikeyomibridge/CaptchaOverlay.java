package mikeyomibridge;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;

/**
 * Streams screenshots of an interactive Cloudflare Turnstile challenge to the mikeyomi window
 * while the extension's captcha dialog is shown, forwards the user's clicks back, and feeds the
 * resulting token (or error) into TachiyomiX's existing {@code turnstileBridge} JavaScript bridge.
 *
 * <p>The visible challenge is rendered by a hidden, off-screen stock Chromium browser (Edge,
 * Chrome or Brave) driven over CDP by {@link RealBrowserCaptcha}; the embedded CEF WebView page
 * only supplies the Turnstile options (sitekey/action/cData/theme) and receives the final bridge
 * message. See {@link RealBrowserCaptcha} for why CEF itself cannot pass the interactive check.
 *
 * <p>Wire protocol (TCP 127.0.0.1:$MIKEYOMI_CAPTCHA_PORT):
 *   Java -> Rust: [u32 BE len][u8 kind=1][i32 BE cropX][i32 BE cropY][i32 BE width][i32 BE height][JPEG bytes]
 *   Rust -> Java: text lines: "click <x> <y>" (image pixel coordinates) or "cancel"
 */
public final class CaptchaOverlay {
    private static volatile int port = -1;
    private static volatile Object provider;
    private static volatile Socket socket;
    private static volatile OutputStream out;
    private static final AtomicBoolean running = new AtomicBoolean(false);
    private static final Object writeLock = new Object();
    private static volatile Runnable cancelHook;
    private static volatile RealBrowserCaptcha currentSolver;

    private CaptchaOverlay() {
    }

    static void initFromEnv() {
        String value = System.getenv("MIKEYOMI_CAPTCHA_PORT");
        if (value != null && !value.trim().isEmpty()) {
            try {
                port = Integer.parseInt(value.trim());
            } catch (NumberFormatException ignored) {
                // disabled
            }
        }
    }

    public static boolean enabled() {
        return port > 0;
    }

    static void setProvider(Object captchaProvider) {
        provider = captchaProvider;
    }

    public static void setCancelHook(Runnable hook) {
        cancelHook = hook;
    }

    public static void clearCancelHook() {
        cancelHook = null;
    }

    public static void show() {
        System.err.println("[captcha] overlay show enabled=" + enabled() + " port=" + port);
        if (!enabled()) {
            return;
        }
        synchronized (writeLock) {
            if (running.get()) {
                return;
            }
            running.set(true);
        }
        Thread thread = new Thread(CaptchaOverlay::runOverlay, "mikeyomi-captcha-overlay");
        thread.setDaemon(true);
        thread.start();
    }

    public static void hide() {
        running.set(false);
        RealBrowserCaptcha solver = currentSolver;
        if (solver != null) {
            solver.cancel();
        }
        closeSocket();
    }

    private static void closeSocket() {
        Socket current = socket;
        socket = null;
        out = null;
        if (current != null) {
            try {
                current.close();
            } catch (Throwable ignored) {
                // already closed
            }
        }
    }

    private static void runOverlay() {
        RealBrowserCaptcha solver = null;
        try {
            RealBrowserCaptcha.Params params = readParams();
            if (params == null) {
                System.err.println("[captcha] could not read captcha parameters from the WebView page");
                injectBridgeMessage("error:200500");
                return;
            }
            System.err.println("[captcha] starting hidden-browser solver for " + params.origin
                    + " (" + params.pageUrl + ")");
            solver = new RealBrowserCaptcha(params, CaptchaOverlay::sendFrame);
            currentSolver = solver;
            RealBrowserCaptcha.Result result = solver.run(() -> running.get());
            if (result != null && running.get()) {
                if (result.isToken) {
                    injectBridgeMessage("token:" + result.value);
                } else {
                    injectBridgeMessage("error:" + result.value);
                }
            }
        } catch (Throwable error) {
            System.err.println("[captcha] overlay error: " + error);
            if (running.get()) {
                String message = String.valueOf(error.getMessage());
                String code = message.contains("no Chromium-based browser") ? "unsupported" : "200500";
                injectBridgeMessage("error:" + code);
            }
        } finally {
            currentSolver = null;
            if (solver != null) {
                try {
                    solver.close();
                } catch (Throwable ignored) {
                    // already closed
                }
            }
            running.set(false);
            closeSocket();
        }
    }

    /**
     * Opens the Rust overlay socket on demand: the window only shows the captcha overlay once a
     * frame arrives (interactive challenge) or the solver is still busy after a few seconds. A
     * challenge that solves invisibly therefore never flashes an overlay.
     */
    private static boolean ensureConnected() {
        Socket existing = socket;
        if (existing != null && !existing.isClosed()) {
            return true;
        }
        int currentPort = port;
        if (currentPort <= 0) {
            return false;
        }
        synchronized (writeLock) {
            existing = socket;
            if (existing != null && !existing.isClosed()) {
                return true;
            }
            try {
                final Socket client = new Socket("127.0.0.1", currentPort);
                client.setTcpNoDelay(true);
                socket = client;
                out = client.getOutputStream();
                Thread reader = new Thread(() -> readCommands(client), "mikeyomi-captcha-cmd");
                reader.setDaemon(true);
                reader.start();
                return true;
            } catch (Throwable error) {
                System.err.println("[captcha] overlay connect failed: " + error);
                return false;
            }
        }
    }

    /** Reads the Turnstile options from the captcha HTML that KcefWebViewProvider is serving. */
    private static RealBrowserCaptcha.Params readParams() {
        Object currentProvider = provider;
        if (currentProvider == null) {
            return null;
        }
        try {
            Field mapField = findField(currentProvider.getClass(), "urlHttpMapping");
            if (mapField != null) {
                mapField.setAccessible(true);
                Object mapObject = mapField.get(currentProvider);
                if (mapObject instanceof Map) {
                    for (Object item : ((Map<?, ?>) mapObject).entrySet()) {
                        Map.Entry<?, ?> entry = (Map.Entry<?, ?>) item;
                        if (entry.getKey() instanceof String && entry.getValue() instanceof String) {
                            String html = (String) entry.getValue();
                            if (html.contains("sitekey")) {
                                RealBrowserCaptcha.Params params =
                                        RealBrowserCaptcha.Params.fromHtml((String) entry.getKey(), html);
                                if (params != null) {
                                    return params;
                                }
                            }
                        }
                    }
                }
            }
        } catch (Throwable error) {
            System.err.println("[captcha] reading WebView page map failed: " + error);
        }
        try {
            String href = cefEvaluate("String(location.href)");
            String html = cefEvaluate("String(document.documentElement.outerHTML)");
            if (href != null && html != null) {
                return RealBrowserCaptcha.Params.fromHtml(href, html);
            }
        } catch (Throwable error) {
            System.err.println("[captcha] reading WebView page DOM failed: " + error);
        }
        return null;
    }

    private static void sendFrame(byte[] jpeg) throws Exception {
        if (out == null && !ensureConnected()) {
            return;
        }
        OutputStream stream = out;
        if (stream == null) {
            return;
        }
        byte[] header = new byte[4 + 17];
        putInt(header, 0, 1 + 16 + jpeg.length);
        header[4] = 1;
        putInt(header, 5, 0);
        putInt(header, 9, 0);
        putInt(header, 13, 0);
        putInt(header, 17, 0);
        synchronized (writeLock) {
            try {
                stream.write(header);
                stream.write(jpeg);
                stream.flush();
            } catch (Throwable ignored) {
                // UI window went away; readCommands sees EOF and cancels the flow
                closeSocket();
            }
        }
    }

    private static void readCommands(Socket connection) {
        try (BufferedReader reader = new BufferedReader(
                new InputStreamReader(connection.getInputStream(), StandardCharsets.UTF_8))) {
            String line;
            while ((line = reader.readLine()) != null) {
                line = line.trim();
                if (line.startsWith("click ")) {
                    String[] parts = line.split("\\s+");
                    if (parts.length >= 3) {
                        try {
                            long x = Math.round(Double.parseDouble(parts[1]));
                            long y = Math.round(Double.parseDouble(parts[2]));
                            RealBrowserCaptcha solver = currentSolver;
                            if (solver != null) {
                                solver.click(x, y);
                            }
                        } catch (Throwable error) {
                            System.err.println("[captcha] click failed: " + error);
                        }
                    }
                } else if (line.equals("cancel")) {
                    System.err.println("[captcha] cancel requested");
                    cancelCurrent();
                    running.set(false);
                    RealBrowserCaptcha solver = currentSolver;
                    if (solver != null) {
                        solver.cancel();
                    }
                }
            }
        } catch (Throwable ignored) {
            // socket closed
        }
        System.err.println("[captcha] command channel closed");
        if (cancelHook != null) {
            cancelCurrent();
        }
        running.set(false);
        RealBrowserCaptcha solver = currentSolver;
        if (solver != null) {
            solver.cancel();
        }
    }

    private static void cancelCurrent() {
        Runnable hook = cancelHook;
        if (hook != null) {
            try {
                hook.run();
                return;
            } catch (Throwable error) {
                System.err.println("[captcha] cancel failed: " + error);
            }
        }
        try {
            android.app.Dialog active = android.app.Dialog.currentShown();
            if (active != null) {
                active.cancel();
            }
        } catch (Throwable ignored) {
            // ignore
        }
    }

    private static void injectBridgeMessage(String message) {
        Object currentProvider = provider;
        if (currentProvider instanceof LightWebViewProvider) {
            String result = ((LightWebViewProvider) currentProvider).deliverBridgeMessage(message);
            System.err.println("[captcha] bridge " + (message.startsWith("token:") ? "token" : "error")
                    + " delivered -> " + result);
            if (!"missing".equals(result)) {
                return;
            }
        }
        try {
            String expr = "if (window.turnstileBridge && typeof window.turnstileBridge.postMessage === 'function') {"
                    + " window.turnstileBridge.postMessage(" + RealBrowserCaptcha.jsonQuote(message)
                    + "); 'ok'; } else { 'missing'; }";
            String result = cefEvaluate(expr);
            System.err.println("[captcha] bridge " + (message.startsWith("token:") ? "token" : "error")
                    + " delivered -> " + result);
        } catch (Throwable error) {
            System.err.println("[captcha] bridge inject failed: " + error);
        }
    }

    private static String cefEvaluate(String expression) throws Exception {
        String params = "{\"expression\":" + RealBrowserCaptcha.jsonQuote(expression)
                + ",\"returnByValue\":true}";
        String json = cdp("Runtime.evaluate", params);
        if (json == null) {
            return null;
        }
        try {
            JsonElement parsed = Json.Default.parseToJsonElement(json);
            if (parsed instanceof JsonObject) {
                JsonElement resultElement = ((JsonObject) parsed).get("result");
                if (resultElement instanceof JsonObject) {
                    JsonElement value = ((JsonObject) resultElement).get("value");
                    if (value instanceof JsonPrimitive) {
                        return ((JsonPrimitive) value).getContent();
                    }
                }
            }
        } catch (Throwable ignored) {
            // not JSON
        }
        return null;
    }

    private static String cdp(String method, String params) throws Exception {
        Object currentProvider = provider;
        if (currentProvider == null) {
            return null;
        }
        Field browserField = findField(currentProvider.getClass(), "browser");
        if (browserField == null) {
            return null;
        }
        browserField.setAccessible(true);
        Object browser = browserField.get(currentProvider);
        if (browser == null) {
            return null;
        }
        Method getClient = findMethod(browser.getClass(), "getDevToolsClient", new Class[0]);
        if (getClient == null) {
            return null;
        }
        getClient.setAccessible(true);
        Object devTools = getClient.invoke(browser);
        if (devTools == null) {
            return null;
        }
        Method execute = findMethod(devTools.getClass(), "executeDevToolsMethod",
                new Class[] {String.class, String.class});
        if (execute == null) {
            return null;
        }
        execute.setAccessible(true);
        Object result = execute.invoke(devTools, method, params);
        if (result == null) {
            return null;
        }
        if (result instanceof Future) {
            Object value = ((Future<?>) result).get(4, TimeUnit.SECONDS);
            return value == null ? null : String.valueOf(value);
        }
        if (result instanceof String) {
            return (String) result;
        }
        Method get = findMethod(result.getClass(), "get", new Class[0]);
        if (get != null) {
            get.setAccessible(true);
            Object value = get.invoke(result);
            return value == null ? null : String.valueOf(value);
        }
        return null;
    }

    private static Field findField(Class<?> type, String name) {
        for (Class<?> current = type; current != null; current = current.getSuperclass()) {
            try {
                return current.getDeclaredField(name);
            } catch (NoSuchFieldException ignored) {
                // keep looking up
            }
        }
        return null;
    }

    private static Method findMethod(Class<?> type, String name, Class<?>[] params) {
        for (Class<?> current = type; current != null; current = current.getSuperclass()) {
            try {
                return current.getDeclaredMethod(name, params);
            } catch (NoSuchMethodException ignored) {
                // keep looking up
            }
        }
        try {
            return type.getMethod(name, params);
        } catch (NoSuchMethodException ignored) {
            return null;
        }
    }

    private static void putInt(byte[] buffer, int offset, int value) {
        buffer[offset] = (byte) (value >>> 24);
        buffer[offset + 1] = (byte) (value >>> 16);
        buffer[offset + 2] = (byte) (value >>> 8);
        buffer[offset + 3] = (byte) value;
    }
}
