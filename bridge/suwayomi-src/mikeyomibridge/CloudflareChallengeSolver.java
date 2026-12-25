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
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionStage;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonArray;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonNull;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;

/**
 * Solves standard Cloudflare "managed challenge" pages (HTTP 403/503 with {@code cf-mitigated:
 * challenge}) in a real installed Chromium-based browser (Edge / Chrome / Brave) running hidden
 * off-screen with a throw-away profile, then returns the resulting cookies (cf_clearance, __cf_bm,
 * ...) and browser User-Agent so OkHttp can retry the request. Mirrors the browser launch / CDP
 * handling of {@link RealBrowserCaptcha} and is used by {@code CloudflareInterceptor}.
 */
public final class CloudflareChallengeSolver {
    public static final class CookieData {
        public final String name;
        public final String value;
        public final String domain;
        public final String path;
        public final long expires;
        public final boolean httpOnly;
        public final boolean secure;

        CookieData(String name, String value, String domain, String path, long expires,
                boolean httpOnly, boolean secure) {
            this.name = name;
            this.value = value;
            this.domain = domain;
            this.path = path;
            this.expires = expires;
            this.httpOnly = httpOnly;
            this.secure = secure;
        }
    }

    public static final class Solution {
        public final String userAgent;
        public final List<CookieData> cookies;

        Solution(String userAgent, List<CookieData> cookies) {
            this.userAgent = userAgent;
            this.cookies = cookies;
        }

        public CookieData findCookie(String name) {
            for (CookieData cookie : cookies) {
                if (name.equals(cookie.name)) {
                    return cookie;
                }
            }
            return null;
        }
    }

    private static final Object SOLVE_LOCK = new Object();

    private CloudflareChallengeSolver() {
    }

    /**
     * Opens {@code url} in a hidden real browser and waits until Cloudflare's managed challenge
     * clears. Returns the resulting cookies + UA, or null on failure/timeout.
     */
    public static Solution solve(String url) {
        synchronized (SOLVE_LOCK) {
            Solver solver = new Solver(url);
            try {
                return solver.run();
            } catch (Throwable error) {
                System.err.println("[cloudflare] solver failed: " + error);
                return null;
            } finally {
                solver.close();
            }
        }
    }

    static void interactive(String url, String domain, Path profile, JsonArray seed, Path file)
            throws Exception {
        Solver solver = new Solver(url);
        solver.profileDir = Files.createDirectories(profile).toFile();
        try {
            solver.launch();
            solver.sync(domain, seed, file);
        } finally {
            solver.close();
        }
    }

    private static final class Solver {
        private final String url;
        private final String origin;
        private final String host;
        private Process process;
        private File profileDir;
        private volatile boolean closed;
        private boolean interactive;
        private HttpClient http;
        private volatile WebSocket ws;
        private volatile String socketError;
        private final Object callLock = new Object();
        private final AtomicInteger nextCdpId = new AtomicInteger();
        private final Map<Integer, CompletableFuture<JsonObject>> pending = new ConcurrentHashMap<>();
        private final StringBuilder partialText = new StringBuilder();

        Solver(String url) {
            this.url = url;
            this.origin = originOf(url);
            this.host = hostOf(url);
        }

        Solution run() throws Exception {
            if (origin == null || host == null) {
                return null;
            }
            launch();
            try {
                call("Runtime.enable", "{}", 4000);
                call("Page.enable", "{}", 4000);
                call("Network.enable", "{}", 4000);
            } catch (Throwable error) {
                // Some methods may be unavailable; polling still works.
            }
            long start = System.currentTimeMillis();
            long lastClick = 0L;
            int attempts = 0;
            while (!closed && System.currentTimeMillis() - start < 32_000L) {
                if (socketError != null) {
                    System.err.println("[cloudflare] CDP closed: " + socketError);
                    break;
                }
                try {
                    PageState state = pollPage();
                    List<CookieData> cookies = readCookies();
                    boolean challenge = state == null || state.challenge;
                    if (state != null && !state.title.isEmpty()) {
                        if (attempts == 0 || System.currentTimeMillis() - start < 2500L) {
                            System.err.println("[cloudflare] browser page: title='" + state.title
                                    + "' url=" + state.url + " challenge=" + challenge
                                    + " cookies=" + cookies.size());
                        }
                    }
                    attempts++;
                    if (cookies.size() > 0 && !challenge) {
                        CookieData clearance = null;
                        for (CookieData cookie : cookies) {
                            if ("cf_clearance".equals(cookie.name)) {
                                clearance = cookie;
                            }
                        }
                        // Either cf_clearance is present, or the real page already loaded without
                        // any challenge marker.
                        boolean siteLoaded = state != null && state.url.startsWith(origin)
                                && !state.title.isEmpty();
                        if (clearance != null || siteLoaded) {
                            String ua = null;
                            try {
                                ua = evaluateString("String(navigator.userAgent)");
                            } catch (Throwable ignored) {
                                // keep null
                            }
                            if (ua == null || ua.isEmpty()) {
                                ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36"
                                        + " (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
                            }
                            System.err.println("[cloudflare] challenge solved in "
                                    + (System.currentTimeMillis() - start) + " ms, cookies="
                                    + cookies.size() + " title='" + state.title + "'");
                            return new Solution(ua, cookies);
                        }
                    }
                    // If the managed challenge shows a Turnstile checkbox, click it (left side of
                    // the Cloudflare iframe) after giving the invisible challenge time to pass.
                    long elapsed = System.currentTimeMillis() - start;
                    if (challenge && elapsed > 7000L && System.currentTimeMillis() - lastClick > 4500L) {
                        if (clickChallengeWidget()) {
                            lastClick = System.currentTimeMillis();
                        }
                    }
                } catch (Throwable error) {
                    // Page may be navigating; retry next tick.
                }
                Thread.sleep(260);
            }
            System.err.println("[cloudflare] challenge not solved within timeout (" + url + ")");
            return null;
        }

        private boolean clickChallengeWidget() {
            try {
                String raw = evaluateString(
                        "(function(){var fs=document.querySelectorAll('iframe');for(var i=0;i<fs.length;i++){"
                                + "var s=fs[i].src||'';if(s.indexOf('challenges.cloudflare.com')>=0){"
                                + "var r=fs[i].getBoundingClientRect();return JSON.stringify({x:r.left+32,y:r.top+r.height/2});}}"
                                + "return '';})()");
                if (raw == null || raw.isEmpty()) {
                    return false;
                }
                JsonElement parsed = Json.Default.parseToJsonElement(raw);
                if (!(parsed instanceof JsonObject)) {
                    return false;
                }
                JsonObject point = (JsonObject) parsed;
                double x = doubleField(point, "x");
                double y = doubleField(point, "y");
                if (x <= 0 || y <= 0) {
                    return false;
                }
                String coords = String.format(Locale.ROOT, "\"x\":%.2f,\"y\":%.2f", x, y);
                System.err.println("[cloudflare] clicking challenge widget at " + x + "," + y);
                call("Input.dispatchMouseEvent", "{\"type\":\"mouseMoved\"," + coords + "}", 3000);
                call("Input.dispatchMouseEvent", "{\"type\":\"mousePressed\"," + coords
                        + ",\"button\":\"left\",\"buttons\":1,\"clickCount\":1}", 3000);
                Thread.sleep(70);
                call("Input.dispatchMouseEvent", "{\"type\":\"mouseReleased\"," + coords
                        + ",\"button\":\"left\",\"buttons\":0,\"clickCount\":1}", 3000);
                return true;
            } catch (Throwable ignored) {
                return false;
            }
        }

        private PageState pollPage() {
            try {
                String raw = evaluateString(
                        "JSON.stringify({t:document.title||'',u:String(location.href),"
                                + "r:document.readyState||'',"
                                + "c:!!(window._cf_chl_opt)||(document.title||'').indexOf('Just a moment')>=0"
                                + "||(document.title||'').indexOf('Attention Required')>=0"
                                + "||(document.title||'').indexOf('Browser verification')>=0"
                                + "||!!document.getElementById('results-inprogress')"
                                + "||(((document.body&&document.body.innerText)||'').indexOf('Verify you are human')>=0)})");
                if (raw == null || raw.isEmpty()) {
                    return null;
                }
                JsonElement parsed = Json.Default.parseToJsonElement(raw);
                if (!(parsed instanceof JsonObject)) {
                    return null;
                }
                JsonObject object = (JsonObject) parsed;
                PageState state = new PageState();
                state.title = stringField(object, "t");
                state.url = stringField(object, "u");
                state.ready = stringField(object, "r");
                state.challenge = booleanField(object, "c");
                return state;
            } catch (Throwable error) {
                return null;
            }
        }

        // Start the profile without a window. Chromium forwards the second invocation
        // to the running profile, so even the first app navigation sees the seeded cookies.
        private void sync(String domain, JsonArray seed, Path file) throws Exception {
            String agent = stringField(call("Browser.getVersion", "{}", 4000), "userAgent");
            if (agent == null || agent.isBlank()) throw new IOException("Missing browser User-Agent");
            if (!seed.isEmpty()) {
                call("Storage.setCookies", "{\"cookies\":" + seed + "}", 4000);
            }
            new ProcessBuilder(findBrowser(), "--user-data-dir=" + profileDir.getAbsolutePath(),
                    "--app=" + url).redirectOutput(ProcessBuilder.Redirect.DISCARD)
                    .redirectError(ProcessBuilder.Redirect.DISCARD).start();
            String target = null;
            long deadline = System.currentTimeMillis() + 15000;
            while (target == null && System.currentTimeMillis() < deadline) {
                JsonArray targets = (JsonArray) call("Target.getTargets", "{}", 4000).get("targetInfos");
                for (JsonElement element : targets) {
                    JsonObject info = (JsonObject) element;
                    String pageUrl = stringField(info, "url");
                    if ("page".equals(stringField(info, "type"))
                            && pageUrl != null && (pageUrl.startsWith("http://") || pageUrl.startsWith("https://"))) {
                        target = stringField(info, "targetId");
                        break;
                    }
                }
                if (target == null) Thread.sleep(100);
            }
            if (target == null) throw new IOException("Missing browser app window");
            JsonArray snapshot = null;
            while (process.isAlive() && socketError == null) {
                try {
                    JsonArray pages = (JsonArray) call("Target.getTargets", "{}", 4000).get("targetInfos");
                    boolean open = false;
                    for (JsonElement element : pages) {
                        if (target.equals(stringField((JsonObject) element, "targetId"))) {
                            open = true;
                            break;
                        }
                    }
                    if (!open) break;
                    snapshot = capture(domain);
                } catch (Exception error) {
                    if (process.isAlive() && socketError == null) throw error;
                    break;
                }
                Thread.sleep(200);
            }
            try {
                // Chromium can discard session cookies before the browser socket closes.
                // Merge the final read with session cookies from the last open window.
                JsonArray last = capture(domain);
                if (snapshot == null) {
                    snapshot = last;
                } else {
                    List<JsonElement> merged = new ArrayList<>(last);
                    for (JsonElement item : snapshot) {
                        JsonObject cookie = (JsonObject) item;
                        if (!cookie.containsKey("expires") && last.stream().noneMatch(other ->
                                sameCookie(cookie, (JsonObject) other))) {
                            merged.add(cookie);
                        }
                    }
                    snapshot = new JsonArray(merged);
                }
            } catch (Exception error) {
                // Chromium usually closes the browser socket with the last window.
                if (snapshot == null) throw error;
                System.err.println("[webview] Using last CDP snapshot after browser exit");
            }
            long httpOnly = snapshot.stream().filter(item -> booleanField((JsonObject) item, "httpOnly")).count();
            System.err.println("[webview] Captured " + snapshot.size() + " cookies via CDP (" + httpOnly + " HttpOnly)");
            WebViewSession.save(file, domain, agent, snapshot);
            if (process.isAlive() && socketError == null) {
                try {
                    call("Browser.close", "{}", 2000);
                } catch (Exception ignored) {
                    // The browser can disconnect before acknowledging Browser.close.
                }
            }
            process.waitFor(5, TimeUnit.SECONDS);
        }

        private boolean sameCookie(JsonObject a, JsonObject b) {
            return a.get("name").equals(b.get("name")) && a.get("path").equals(b.get("path"))
                    && a.get("domain").equals(b.get("domain"));
        }

        private JsonArray capture(String domain) throws Exception {
            JsonArray all = (JsonArray) call("Storage.getCookies", "{}", 4000).get("cookies");
            List<JsonElement> selected = new ArrayList<>();
            for (JsonElement item : all) {
                JsonObject cookie = (JsonObject) item;
                String host = stringField(cookie, "domain");
                if (host.startsWith(".")) host = host.substring(1);
                if (!WebViewSession.belongsTo(domain, host)) continue;
                // CookieParam accepts these fields. Session cookies must omit expires when seeded.
                Map<String, JsonElement> fields = new java.util.LinkedHashMap<>();
                for (String key : List.of("name", "value", "domain", "path", "secure", "httpOnly", "sameSite")) {
                    if (cookie.containsKey(key)) fields.put(key, cookie.get(key));
                }
                if (doubleField(cookie, "expires") > 0) fields.put("expires", cookie.get("expires"));
                selected.add(new JsonObject(fields));
            }
            return new JsonArray(selected);
        }

        private List<CookieData> readCookies() {
            List<CookieData> out = new ArrayList<>();
            try {
                JsonObject result = call("Network.getAllCookies", "{}", 4000);
                if (result == null) {
                    return out;
                }
                JsonElement cookiesElement = result.get("cookies");
                if (!(cookiesElement instanceof JsonArray)) {
                    return out;
                }
                for (JsonElement item : (JsonArray) cookiesElement) {
                    if (!(item instanceof JsonObject)) {
                        continue;
                    }
                    JsonObject cookie = (JsonObject) item;
                    String domain = stringField(cookie, "domain");
                    if (domain == null) {
                        continue;
                    }
                    String bare = domain.startsWith(".") ? domain.substring(1) : domain;
                    if (!host.equals(bare) && !host.endsWith("." + bare)) {
                        continue;
                    }
                    String name = stringField(cookie, "name");
                    String value = stringField(cookie, "value");
                    if (name == null || name.isEmpty() || value == null) {
                        continue;
                    }
                    String path = stringField(cookie, "path");
                    long expires = (long) doubleField(cookie, "expires");
                    out.add(new CookieData(
                            name,
                            value,
                            domain,
                            path == null || path.isEmpty() ? "/" : path,
                            (long) expires,
                            booleanField(cookie, "httpOnly"),
                            booleanField(cookie, "secure")));
                }
            } catch (Throwable ignored) {
                // retry next tick
            }
            return out;
        }

        // -------------------------------------------------------------- browser process

        private void launch() throws Exception {
            String browser = findBrowser();
            if (browser == null) {
                throw new IOException("no Chromium-based browser found");
            }
            interactive = profileDir != null;
            System.err.println("[browser] Launching " + (interactive ? "interactive" : "hidden") + " browser: " + browser);
            if (!interactive) profileDir = Files.createTempDirectory("mikeyomi-cf-browser-").toFile();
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
            if (interactive) {
                command.add("--remote-debugging-address=127.0.0.1");
                command.add("--no-startup-window");
            } else {
                command.add("--window-position=-2400,-2400");
                command.add("--window-size=640,520");
                command.add("--lang=tr-TR");
                command.add(url);
            }
            ProcessBuilder builder = new ProcessBuilder(command);
            builder.redirectOutput(ProcessBuilder.Redirect.DISCARD);
            builder.redirectError(ProcessBuilder.Redirect.DISCARD);
            Process started = builder.start();
            process = started;
            if (!interactive) startWindowGuard(started.pid());

            long deadline = System.currentTimeMillis() + 20_000L;
            http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(3)).build();
            String wsUrl = interactive ? findBrowserWebSocket(debugPort, deadline)
                    : findPageWebSocket(debugPort, started, deadline);
            if (wsUrl == null) {
                throw new IOException("Browser has no DevTools target");
            }
            connectWebSocket(wsUrl);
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
            if (pf86 != null) candidates.add(pf86 + "\\Microsoft\\Edge\\Application\\msedge.exe");
            if (pf != null) candidates.add(pf + "\\Microsoft\\Edge\\Application\\msedge.exe");
            if (local != null) candidates.add(local + "\\Google\\Chrome\\Application\\chrome.exe");
            if (pf != null) candidates.add(pf + "\\Google\\Chrome\\Application\\chrome.exe");
            if (pf86 != null) candidates.add(pf86 + "\\Google\\Chrome\\Application\\chrome.exe");
            if (local != null) candidates.add(local + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
            if (pf != null) candidates.add(pf + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
            if (pf86 != null) candidates.add(pf86 + "\\BraveSoftware\\Brave-Browser\\Application\\brave.exe");
            if (local != null) candidates.add(local + "\\Chromium\\Application\\chrome.exe");
            // Some Windows installations have only the versioned EdgeCore executable.
            if (pf86 != null) {
                Path core = Path.of(pf86, "Microsoft", "EdgeCore");
                if (Files.isDirectory(core)) {
                    try (var versions = Files.list(core)) {
                        versions.map(dir -> dir.resolve("msedge.exe")).filter(Files::isRegularFile)
                                .sorted(java.util.Comparator.comparingLong((Path exe) ->
                                        exe.toFile().lastModified()).reversed())
                                .forEach(exe -> candidates.add(exe.toString()));
                    } catch (IOException ignored) {
                        // Keep checking the remaining browser locations.
                    }
                }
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
                while (!closed) {
                    Process current = process;
                    if (current == null || !current.isAlive()) {
                        return;
                    }
                    try {
                        hideBrowserWindows(pid);
                    } catch (Throwable ignored) {
                        return;
                    }
                    try {
                        Thread.sleep(120);
                    } catch (InterruptedException interrupted) {
                        return;
                    }
                }
            }, "mikeyomi-cf-window");
            thread.setDaemon(true);
            thread.start();
        }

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
                int style = User32.INSTANCE.GetWindowLong(hwnd, -20);
                int wanted = style | 0x00000080;
                if (wanted != style) {
                    User32.INSTANCE.SetWindowLong(hwnd, -20, wanted);
                    User32.INSTANCE.SetWindowPos(hwnd, null, -2400, -2400, 0, 0,
                            0x0001 | 0x0004 | 0x0010 | 0x0020);
                }
                return true;
            }, null);
        }

        private String findBrowserWebSocket(int port, long deadline) throws Exception {
            while (System.currentTimeMillis() < deadline && process.isAlive()) {
                try {
                    HttpRequest request = HttpRequest.newBuilder(URI.create("http://127.0.0.1:" + port + "/json/version"))
                            .timeout(Duration.ofSeconds(2)).build();
                    String body = http.send(request, HttpResponse.BodyHandlers.ofString()).body();
                    return stringField((JsonObject) Json.Default.parseToJsonElement(body), "webSocketDebuggerUrl");
                } catch (IOException ignored) {
                    Thread.sleep(150);
                }
            }
            return null;
        }

        private String findPageWebSocket(int port, Process started, long deadline) throws Exception {
            while (System.currentTimeMillis() < deadline && started.isAlive() && !closed) {
                try {
                    HttpRequest request = HttpRequest.newBuilder(
                            URI.create("http://127.0.0.1:" + port + "/json/list"))
                            .timeout(Duration.ofSeconds(3))
                            .GET()
                            .build();
                    HttpResponse<String> response = http.send(request,
                            HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
                    if (response.statusCode() == 200) {
                        JsonElement parsed = Json.Default.parseToJsonElement(response.body());
                        if (parsed instanceof JsonArray) {
                            String fallback = null;
                            for (JsonElement item : (JsonArray) parsed) {
                                if (!(item instanceof JsonObject)) {
                                    continue;
                                }
                                JsonObject target = (JsonObject) item;
                                String type = stringField(target, "type");
                                String pageUrl = stringField(target, "url");
                                String wsUrl = stringField(target, "webSocketDebuggerUrl");
                                if (!"page".equals(type) || wsUrl == null || wsUrl.isEmpty()) {
                                    continue;
                                }
                                if (pageUrl != null && pageUrl.startsWith(origin)) {
                                    return wsUrl;
                                }
                                // Challenges may redirect to another origin (e.g. MangaDex edge
                                // challenge on mangadex.org for uploads.mangadex.org assets).
                                if (fallback == null) {
                                    fallback = wsUrl;
                                }
                            }
                            if (fallback != null) {
                                return fallback;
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

        void close() {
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
            failPending(new IOException("cloudflare solver closed"));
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
            if (!interactive) deleteProfile();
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

        // -------------------------------------------------------------- CDP over WebSocket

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
            if (value instanceof JsonPrimitive && !(value instanceof JsonNull)) {
                return ((JsonPrimitive) value).getContent();
            }
            return null;
        }
    }

    private static final class PageState {
        String title = "";
        String url = "";
        String ready = "";
        boolean challenge = true;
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

    private static String hostOf(String url) {
        try {
            String host = URI.create(url).getHost();
            return host == null ? null : host.toLowerCase(Locale.ROOT);
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static String stringField(JsonObject object, String key) {
        JsonElement element = object.get(key);
        if (element instanceof JsonPrimitive && !(element instanceof JsonNull)) {
            return ((JsonPrimitive) element).getContent();
        }
        return "";
    }

    private static boolean booleanField(JsonObject object, String key) {
        JsonElement element = object.get(key);
        return element instanceof JsonPrimitive && !(element instanceof JsonNull)
                && "true".equals(((JsonPrimitive) element).getContent());
    }

    private static double doubleField(JsonObject object, String key) {
        JsonElement element = object.get(key);
        if (element instanceof JsonPrimitive && !(element instanceof JsonNull)) {
            try {
                return Double.parseDouble(((JsonPrimitive) element).getContent());
            } catch (Throwable ignored) {
                return 0.0;
            }
        }
        return 0.0;
    }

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
