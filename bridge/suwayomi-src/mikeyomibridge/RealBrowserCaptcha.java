package mikeyomibridge;

import com.sun.jna.platform.win32.User32;
import com.sun.jna.ptr.IntByReference;
import java.io.File;
import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.net.http.WebSocket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonArray;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonNull;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;

/**
 * Solves a Cloudflare Turnstile challenge in a real, installed Chromium-based browser (Microsoft
 * Edge, Google Chrome or Brave) running headful in an off-screen helper window.
 *
 * <p>Why not CEF: the embedded kcef WebView is an off-screen windowless Chromium build whose
 * client hints lack the Google Chrome brand and whose environment is classified as headless by
 * Turnstile, so the interactive checkbox always ends in error 600010 ("Challenge not solved").
 * A stock desktop browser on the same machine and network passes the same sitekey automatically.
 *
 * <p>This helper launches the browser with a throw-away profile, hides its window from the
 * taskbar/Alt-Tab and moves it off-screen, injects a copy of the TachiyomiX Turnstile page into
 * the extension's origin through the DevTools protocol, streams screenshots to the mikeyomi
 * overlay and forwards the user's clicks. The resulting token (or error code) is returned to
 * {@link CaptchaOverlay}, which hands it to the extension's existing JavaScript bridge.
 */
final class RealBrowserCaptcha {
    interface FrameSink {
        void send(byte[] jpeg) throws Exception;
    }

    static final class Result {
        final boolean isToken;
        final String value;

        private Result(boolean isToken, String value) {
            this.isToken = isToken;
            this.value = value;
        }

        static Result token(String value) {
            return new Result(true, value);
        }

        static Result error(String value) {
            return new Result(false, value);
        }
    }

    static final class Params {
        final String pageUrl;
        final String origin;
        final String html;

        private Params(String pageUrl, String origin, String html) {
            this.pageUrl = pageUrl;
            this.origin = origin;
            this.html = html;
        }

        /**
         * Takes TachiyomiX's own captcha HTML (served by the CEF WebView) and adds a small shim
         * for the {@code turnstileBridge} JavaScript interface so its callbacks work in a normal
         * browser page too.
         */
        static Params fromHtml(String pageUrl, String html) {
            if (pageUrl == null || html == null || !html.contains("turnstile")) {
                return null;
            }
            String origin = originOf(pageUrl);
            if (origin == null) {
                return null;
            }
            // Use a lightweight same-origin document (robots.txt) instead of the real chapter page:
            // once the full site page finishes loading its scripts, Turnstile's invisible challenge
            // stops completing in this helper browser. A plain-text origin document keeps the
            // origin (needed for Turnstile's hostname check) without running the site's JavaScript.
            String launchUrl = origin + "/robots.txt";
            return new Params(launchUrl, origin, injectBridgeShim(html));
        }

        private static String originOf(String url) {
            try {
                URI uri = URI.create(url);
                String scheme = uri.getScheme();
                String host = uri.getHost();
                if (scheme == null || host == null) {
                    return null;
                }
                int port = uri.getPort();
                return scheme + "://" + host + (port > 0 ? ":" + port : "");
            } catch (Throwable ignored) {
                return null;
            }
        }

        private static String injectBridgeShim(String html) {
            String shim = "<script>\n"
                    + "window.__mikeyomi = { token: null, error: null, show: false, hide: false, events: [] };\n"
                    + "window.turnstileBridge = { postMessage: function(m) {\n"
                    + "  m = String(m);\n"
                    + "  if (m.indexOf('token:') === 0) { window.__mikeyomi.token = m.substring(6); window.__mikeyomi.events.push('token'); }\n"
                    + "  else if (m.indexOf('error:') === 0) { window.__mikeyomi.error = m.substring(6); window.__mikeyomi.events.push('error'); }\n"
                    + "  else if (m === 'show') { window.__mikeyomi.show = true; window.__mikeyomi.events.push('show'); }\n"
                    + "  else if (m === 'hide') { window.__mikeyomi.hide = true; window.__mikeyomi.events.push('hide'); }\n"
                    + "} };\n"
                    + "</script>\n";
            String lower = html.toLowerCase(Locale.ROOT);
            int head = lower.indexOf("<head>");
            if (head >= 0) {
                int insert = head + 6;
                return html.substring(0, insert) + "\n" + shim + html.substring(insert);
            }
            return shim + html;
        }
    }

    private static final class PageState {
        String token;
        String error;
        boolean show;
    }

    private static final Set<RealBrowserCaptcha> LIVE = Collections.synchronizedSet(new HashSet<>());

    static {
        try {
            Runtime.getRuntime().addShutdownHook(new Thread(() -> {
                List<RealBrowserCaptcha> copy;
                synchronized (LIVE) {
                    copy = new ArrayList<>(LIVE);
                }
                for (RealBrowserCaptcha solver : copy) {
                    try {
                        solver.killProcess();
                    } catch (Throwable ignored) {
                        // shutting down
                    }
                    try {
                        solver.deleteProfile();
                    } catch (Throwable ignored) {
                        // shutting down
                    }
                }
            }, "mikeyomi-captcha-browser-cleanup"));
        } catch (Throwable ignored) {
            // ignore
        }
    }

    private final Params params;
    private final FrameSink sink;

    private volatile Process process;
    private volatile boolean cancelled;
    private volatile boolean closed;
    private volatile WebSocket ws;
    private volatile String socketError;
    private File profileDir;
    private HttpClient http;

    private final Object callLock = new Object();
    private final AtomicInteger nextCdpId = new AtomicInteger();
    private final Map<Integer, CompletableFuture<JsonObject>> pending = new ConcurrentHashMap<>();
    private final StringBuilder partialText = new StringBuilder();
    private volatile double dpr = 1.0;

    RealBrowserCaptcha(Params params, FrameSink sink) {
        this.params = params;
        this.sink = sink;
    }

    /** Runs the whole solve loop until token, error, cancellation or timeout. Always cleans up. */
    Result run(BooleanSupplier active) throws Exception {
        LIVE.add(this);
        try {
            launch();
            waitForPageAndInject();
            try {
                String dprRaw = evaluateString("String(window.devicePixelRatio || 1)");
                if (dprRaw != null) {
                    dpr = Double.parseDouble(dprRaw.trim());
                }
            } catch (Throwable ignored) {
                dpr = 1.0;
            }
            long start = System.currentTimeMillis();
            long solveStart = System.currentTimeMillis();
            int consecutiveErrors = 0;
            boolean loggedShow = false;
            boolean streaming = false;
            while (active.getAsBoolean() && !cancelled && !closed
                    && System.currentTimeMillis() - start < 165_000L) {
                long cycleStart = System.currentTimeMillis();
                try {
                    PageState state = pollState();
                    if (state != null) {
                        consecutiveErrors = 0;
                        if (state.show && !loggedShow) {
                            loggedShow = true;
                            System.err.println("[captcha] turnstile asks for interaction in hidden browser");
                        }
                        if (state.token != null && !state.token.isEmpty()) {
                            return Result.token(state.token);
                        }
                        if (state.error != null && !state.error.isEmpty()) {
                            String code = "render_exception".equals(state.error) ? "200500" : state.error;
                            return Result.error(code);
                        }
                    }
                    if (!streaming && ((state != null && state.show)
                            || System.currentTimeMillis() - solveStart > 6000L)) {
                        streaming = true;
                    }
                    if (streaming) {
                        byte[] jpeg = capture();
                        if (jpeg != null && jpeg.length > 0) {
                            sink.send(jpeg);
                        }
                    }
                } catch (Throwable error) {
                    if (!active.getAsBoolean() || cancelled || closed) {
                        break;
                    }
                    consecutiveErrors++;
                    if (consecutiveErrors >= 25) {
                        throw new IOException("captcha browser stopped responding: " + error);
                    }
                }
                long sleep = 140L - (System.currentTimeMillis() - cycleStart);
                if (sleep > 0) {
                    Thread.sleep(sleep);
                }
            }
            return null;
        } finally {
            close();
        }
    }

    void click(long imageX, long imageY) {
        if (closed || cancelled) {
            return;
        }
        try {
            double cssX = imageX / (dpr > 0 ? dpr : 1.0);
            double cssY = imageY / (dpr > 0 ? dpr : 1.0);
            String coords = String.format(Locale.ROOT, "\"x\":%.2f,\"y\":%.2f", cssX, cssY);
            call("Input.dispatchMouseEvent", "{\"type\":\"mouseMoved\"," + coords + "}", 4000);
            call("Input.dispatchMouseEvent", "{\"type\":\"mousePressed\"," + coords
                    + ",\"button\":\"left\",\"buttons\":1,\"clickCount\":1}", 4000);
            Thread.sleep(70);
            call("Input.dispatchMouseEvent", "{\"type\":\"mouseReleased\"," + coords
                    + ",\"button\":\"left\",\"buttons\":0,\"clickCount\":1}", 4000);
        } catch (Throwable error) {
            System.err.println("[captcha] browser click failed: " + error);
        }
    }

    void cancel() {
        cancelled = true;
        WebSocket socket = ws;
        if (socket != null) {
            try {
                socket.abort();
            } catch (Throwable ignored) {
                // already gone
            }
        }
        // Unblock any in-flight CDP call immediately so the run loop can clean up.
        failPending(new IOException("captcha browser cancelled"));
    }

    void close() {
        cancelled = true;
        closed = true;
        WebSocket socket = ws;
        ws = null;
        if (socket != null) {
            try {
                socket.abort();
            } catch (Throwable ignored) {
                // already gone
            }
        }
        failPending(new IOException("captcha browser closed"));
        LIVE.remove(this);
        killProcess();
        deleteProfile();
    }

    // ------------------------------------------------------------------ browser process

    private void launch() throws Exception {
        String browser = findBrowser();
        if (browser == null) {
            throw new IOException("no Chromium-based browser found");
        }
        System.err.println("[captcha] launching hidden browser: " + browser);
        profileDir = Files.createTempDirectory("mikeyomi-captcha-browser-").toFile();
        int debugPort;
        try (java.net.ServerSocket probe = new java.net.ServerSocket(0)) {
            debugPort = probe.getLocalPort();
        }
        List<String> command = new ArrayList<>();
        command.add(browser);
        command.add("--user-data-dir=" + profileDir.getAbsolutePath());
        command.add("--remote-debugging-port=" + debugPort);
        command.add("--no-first-run");
        command.add("--no-default-browser-check");
        command.add("--disable-component-update");
        command.add("--disable-background-networking");
        command.add("--disable-sync");
        command.add("--disable-backgrounding-occluded-windows");
        command.add("--disable-renderer-backgrounding");
        command.add("--disable-features=CalculateNativeWinOcclusion");
        command.add("--disable-dev-shm-usage");
        command.add("--window-position=-2400,-2400");
        command.add("--window-size=520,390");
        command.add("--lang=tr-TR");
        command.add(params.pageUrl);
        ProcessBuilder builder = new ProcessBuilder(command);
        builder.redirectOutput(ProcessBuilder.Redirect.DISCARD);
        builder.redirectError(ProcessBuilder.Redirect.DISCARD);
        Process started = builder.start();
        process = started;
        startWindowGuard(started.pid());

        long deadline = System.currentTimeMillis() + 25_000L;
        http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(3)).build();
        String wsUrl = findPageWebSocket(debugPort, started, deadline);
        if (wsUrl == null) {
            throw new IOException("hidden browser has no page target");
        }
        connectWebSocket(wsUrl);
        try {
            call("Runtime.enable", "{}", 5000);
            call("Page.enable", "{}", 5000);
        } catch (Throwable error) {
            System.err.println("[captcha] page domains enable failed: " + error);
        }
    }

    private static String findBrowser() {
        String override = System.getenv("MIKEYOMI_CAPTCHA_BROWSER");
        if (override != null && new File(override).isFile()) {
            return override;
        }
        String pf = System.getenv("ProgramFiles");
        String pf86 = System.getenv("ProgramFiles(x86)");
        String local = System.getenv("LOCALAPPDATA");
        List<String> candidates = new ArrayList<>();
        if (pf86 != null) {
            candidates.add(pf86 + "\\Microsoft\\Edge\\Application\\msedge.exe");
        }
        if (pf != null) {
            candidates.add(pf + "\\Microsoft\\Edge\\Application\\msedge.exe");
        }
        if (local != null) {
            candidates.add(local + "\\Google\\Chrome\\Application\\chrome.exe");
        }
        if (pf != null) {
            candidates.add(pf + "\\Google\\Chrome\\Application\\chrome.exe");
        }
        if (pf86 != null) {
            candidates.add(pf86 + "\\Google\\Chrome\\Application\\chrome.exe");
        }
        if (local != null) {
            candidates.add(local + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
        }
        if (pf != null) {
            candidates.add(pf + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
        }
        if (pf86 != null) {
            candidates.add(pf86 + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
        }
        if (local != null) {
            candidates.add(local + "\\Chromium\\Application\\chrome.exe");
        }
        candidates.add("/usr/bin/google-chrome");
        candidates.add("/usr/bin/google-chrome-stable");
        candidates.add("/usr/bin/chromium");
        candidates.add("/usr/bin/chromium-browser");
        candidates.add("/usr/bin/microsoft-edge");
        candidates.add("/usr/bin/microsoft-edge-stable");
        candidates.add("/usr/bin/brave-browser");
        candidates.add("/usr/bin/brave");
        candidates.add("/snap/bin/chromium");
        candidates.add("/snap/bin/brave");
        for (String candidate : candidates) {
            if (new File(candidate).isFile()) {
                return candidate;
            }
        }
        return null;
    }

    private void startWindowGuard(final long pid) {
        Thread thread = new Thread(() -> {
            boolean jnaAvailable = true;
            while (!closed && !cancelled) {
                Process current = process;
                if (current == null || !current.isAlive()) {
                    return;
                }
                if (jnaAvailable) {
                    try {
                        hideBrowserWindows(pid);
                    } catch (Throwable error) {
                        jnaAvailable = false;
                        System.err.println("[captcha] window guard unavailable: " + error);
                    }
                }
                try {
                    Thread.sleep(120);
                } catch (InterruptedException interrupted) {
                    return;
                }
            }
        }, "mikeyomi-captcha-window");
        thread.setDaemon(true);
        thread.start();
    }

    /** Keeps every visible top-level window of the helper browser off-screen and out of the taskbar. */
    private static void hideBrowserWindows(final long pid) {
        if (!System.getProperty("os.name", "").toLowerCase(java.util.Locale.ROOT).contains("win")) {
                return;
            }
            User32.INSTANCE.EnumWindows((hwnd, data) -> {
            IntByReference pidRef = new IntByReference();
            User32.INSTANCE.GetWindowThreadProcessId(hwnd, pidRef);
            if (pidRef.getValue() != (int) pid) {
                return true;
            }
            if (!User32.INSTANCE.IsWindowVisible(hwnd)) {
                return true;
            }
            int style = User32.INSTANCE.GetWindowLong(hwnd, -20); // GWL_EXSTYLE
            int wanted = style | 0x00000080; // WS_EX_TOOLWINDOW (keeps it out of the taskbar / Alt-Tab)
            if (wanted != style) {
                User32.INSTANCE.SetWindowLong(hwnd, -20, wanted);
                User32.INSTANCE.SetWindowPos(hwnd, null, -2400, -2400, 0, 0,
                        0x0001 | 0x0004 | 0x0010 | 0x0020); // NOSIZE|NOZORDER|NOACTIVATE|FRAMECHANGED
            }
            return true;
        }, null);
    }

    private String findPageWebSocket(int port, Process started, long deadline) throws Exception {
        while (System.currentTimeMillis() < deadline && started.isAlive() && !cancelled) {
            try {
                HttpRequest request = HttpRequest.newBuilder(
                        URI.create("http://127.0.0.1:" + port + "/json/list"))
                        .timeout(Duration.ofSeconds(3))
                        .GET()
                        .build();
                HttpResponse<String> response = http.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
                if (response.statusCode() == 200) {
                    JsonElement parsed = Json.Default.parseToJsonElement(response.body());
                    if (parsed instanceof JsonArray) {
                        for (JsonElement item : (JsonArray) parsed) {
                            if (!(item instanceof JsonObject)) {
                                continue;
                            }
                            JsonObject target = (JsonObject) item;
                            String type = stringField(target, "type");
                            String url = stringField(target, "url");
                            String wsUrl = stringField(target, "webSocketDebuggerUrl");
                            if ("page".equals(type) && wsUrl != null && !wsUrl.isEmpty()
                                    && url != null && url.startsWith(params.origin)) {
                                System.err.println("[captcha] hidden browser target: " + url);
                                return wsUrl;
                            }
                        }
                    }
                }
            } catch (Throwable ignored) {
                // browser not listening yet
            }
            Thread.sleep(150);
        }
        return null;
    }

    private static String stringField(JsonObject object, String key) {
        JsonElement element = object.get(key);
        // JsonNull extends JsonPrimitive in kotlinx.serialization, so exclude it explicitly.
        if (element instanceof JsonPrimitive && !(element instanceof JsonNull)) {
            return ((JsonPrimitive) element).getContent();
        }
        return null;
    }

    private void killProcess() {
        Process current = process;
        process = null;
        if (current != null) {
            try {
                List<ProcessHandle> descendants = new ArrayList<>();
                current.descendants().forEach(descendants::add);
                for (ProcessHandle handle : descendants) {
                    try {
                        handle.destroyForcibly();
                    } catch (Throwable ignored) {
                        // already gone
                    }
                }
                current.destroyForcibly();
                current.waitFor(3, TimeUnit.SECONDS);
            } catch (Throwable ignored) {
                // best effort
            }
        }
    }

    private void deleteProfile() {
        File dir = profileDir;
        profileDir = null;
        if (dir == null) {
            return;
        }
        for (int i = 0; i < 8; i++) {
            if (deleteRecursively(dir.toPath())) {
                return;
            }
            try {
                Thread.sleep(150);
            } catch (InterruptedException interrupted) {
                return;
            }
        }
    }

    private static boolean deleteRecursively(Path root) {
        if (!Files.exists(root)) {
            return true;
        }
        try {
            List<Path> paths = new ArrayList<>();
            Files.walk(root).forEach(paths::add);
            paths.sort((a, b) -> b.getNameCount() - a.getNameCount());
            for (Path path : paths) {
                try {
                    Files.deleteIfExists(path);
                } catch (Throwable ignored) {
                    // locked file, retry later
                }
            }
            return !Files.exists(root);
        } catch (Throwable ignored) {
            return false;
        }
    }

    // ------------------------------------------------------------------ CDP over WebSocket

    private void connectWebSocket(String wsUrl) throws Exception {
        WebSocket.Listener listener = new WebSocket.Listener() {
            @Override
            public void onOpen(WebSocket webSocket) {
                webSocket.request(1);
            }

            @Override
            public CompletionStage<?> onText(WebSocket webSocket, CharSequence data, boolean last) {
                partialText.append(data);
                if (last) {
                    String message = partialText.toString();
                    partialText.setLength(0);
                    handleCdpMessage(message);
                }
                webSocket.request(1);
                return null;
            }

            @Override
            public CompletionStage<?> onClose(WebSocket webSocket, int statusCode, String reason) {
                socketError = "CDP closed (" + statusCode + ") " + reason;
                failPending(new IOException(socketError));
                return null;
            }

            @Override
            public void onError(WebSocket webSocket, Throwable error) {
                socketError = "CDP socket error: " + error;
                failPending(new IOException(socketError));
            }
        };
        HttpClient client = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
        ws = client.newWebSocketBuilder()
                .connectTimeout(Duration.ofSeconds(6))
                .buildAsync(URI.create(wsUrl), listener)
                .get(10, TimeUnit.SECONDS);
    }

    private void handleCdpMessage(String text) {
        try {
            JsonElement parsed = Json.Default.parseToJsonElement(text);
            if (!(parsed instanceof JsonObject)) {
                return;
            }
            JsonObject object = (JsonObject) parsed;
            JsonElement idElement = object.get("id");
            if (!(idElement instanceof JsonPrimitive)) {
                return;
            }
            int id = Integer.parseInt(((JsonPrimitive) idElement).getContent());
            CompletableFuture<JsonObject> future = pending.remove(id);
            if (future != null) {
                future.complete(object);
            }
        } catch (Throwable ignored) {
            // ignore malformed/event messages
        }
    }

    private void failPending(IOException error) {
        for (Integer id : new ArrayList<>(pending.keySet())) {
            CompletableFuture<JsonObject> future = pending.remove(id);
            if (future != null) {
                future.completeExceptionally(error);
            }
        }
    }

    private JsonObject call(String method, String paramsJson, long timeoutMs) throws Exception {
        synchronized (callLock) {
            WebSocket socket = ws;
            if (socket == null) {
                throw new IOException(socketError != null ? socketError : "CDP not connected");
            }
            int id = nextCdpId.incrementAndGet();
            CompletableFuture<JsonObject> future = new CompletableFuture<>();
            pending.put(id, future);
            String message = "{\"id\":" + id + ",\"method\":\"" + method + "\",\"params\":"
                    + (paramsJson == null || paramsJson.isEmpty() ? "{}" : paramsJson) + "}";
            try {
                socket.sendText(message, true).get(5, TimeUnit.SECONDS);
                JsonObject response = future.get(timeoutMs, TimeUnit.MILLISECONDS);
                JsonElement error = response.get("error");
                if (error != null && !(error instanceof JsonNull)) {
                    throw new IOException("CDP " + method + " failed: " + error);
                }
                JsonElement result = response.get("result");
                return result instanceof JsonObject ? (JsonObject) result : null;
            } catch (java.util.concurrent.TimeoutException timeout) {
                throw new IOException("CDP " + method + " timed out");
            } finally {
                pending.remove(id);
            }
        }
    }

    private String evaluateString(String expression) throws Exception {
        JsonObject result = call("Runtime.evaluate",
                "{\"expression\":" + jsonQuote(expression) + ",\"returnByValue\":true}", 8000);
        if (result == null) {
            return null;
        }
        JsonElement resultElement = result.get("result");
        if (!(resultElement instanceof JsonObject)) {
            return null;
        }
        JsonElement value = ((JsonObject) resultElement).get("value");
        if (value instanceof JsonPrimitive) {
            return ((JsonPrimitive) value).getContent();
        }
        return null;
    }

    private void waitForPageAndInject() throws Exception {
        // Let the browser finish its normal startup navigation before touching the page via CDP.
        Thread.sleep(800);
        long start = System.currentTimeMillis();
        boolean injected = false;
        while (System.currentTimeMillis() - start < 25_000L && !cancelled && !closed) {
            if (socketError != null) {
                throw new IOException(socketError);
            }
            String href = null;
            String ready = null;
            try {
                href = evaluateString("String(location.href)");
                ready = evaluateString("String(document.readyState)");
            } catch (Throwable ignored) {
                // page still navigating
            }
            boolean originLoaded = href != null && href.startsWith(params.origin)
                    && ("complete".equals(ready) || System.currentTimeMillis() - start > 9000L);
            if (originLoaded) {
                String inject = "(() => { document.open(); document.write(" + jsonQuote(params.html)
                        + "); document.close(); return location.href; })()";
                try {
                    evaluateString(inject);
                } catch (Throwable ignored) {
                    // retry below
                }
                for (int i = 0; i < 20; i++) {
                    Thread.sleep(120);
                    String probe = null;
                    try {
                        probe = evaluateString("String(typeof window.__mikeyomi)");
                    } catch (Throwable ignored) {
                        // verify again
                    }
                    if ("object".equals(probe)) {
                        injected = true;
                        break;
                    }
                }
                if (injected) {
                    return;
                }
            }
            Thread.sleep(180);
        }
        throw new IOException("captcha page was not ready in the hidden browser");
    }

    private PageState pollState() throws Exception {
        String raw = evaluateString("JSON.stringify({t:(window.__mikeyomi&&window.__mikeyomi.token)||null,"
                + "e:(window.__mikeyomi&&window.__mikeyomi.error)||null,"
                + "s:!!(window.__mikeyomi&&window.__mikeyomi.show),"
                + "h:!!(window.__mikeyomi&&window.__mikeyomi.hide)})");
        if (raw == null || raw.isEmpty()) {
            return null;
        }
        JsonElement parsed = Json.Default.parseToJsonElement(raw);
        if (!(parsed instanceof JsonObject)) {
            return null;
        }
        JsonObject object = (JsonObject) parsed;
        PageState state = new PageState();
        state.token = stringField(object, "t");
        state.error = stringField(object, "e");
        JsonElement showElement = object.get("s");
        state.show = showElement instanceof JsonPrimitive && !(showElement instanceof JsonNull)
                && "true".equals(((JsonPrimitive) showElement).getContent());
        return state;
    }

    private byte[] capture() throws Exception {
        JsonObject result = call("Page.captureScreenshot", "{\"format\":\"jpeg\",\"quality\":76}", 10_000);
        if (result == null) {
            return null;
        }
        JsonElement data = result.get("data");
        if (!(data instanceof JsonPrimitive)) {
            return null;
        }
        return Base64.getDecoder().decode(((JsonPrimitive) data).getContent());
    }

    /** Minimal JSON string literal encoder (quotes, backslashes and control characters). */
    static String jsonQuote(String value) {
        StringBuilder out = new StringBuilder(value.length() + 16);
        out.append('"');
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            switch (c) {
                case '"':
                    out.append("\\\"");
                    break;
                case '\\':
                    out.append("\\\\");
                    break;
                case '\n':
                    out.append("\\n");
                    break;
                case '\r':
                    out.append("\\r");
                    break;
                case '\t':
                    out.append("\\t");
                    break;
                case '\b':
                    out.append("\\b");
                    break;
                case '\f':
                    out.append("\\f");
                    break;
                default:
                    if (c < 0x20) {
                        out.append(String.format(Locale.ROOT, "\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
            }
        }
        out.append('"');
        return out.toString();
    }
}
