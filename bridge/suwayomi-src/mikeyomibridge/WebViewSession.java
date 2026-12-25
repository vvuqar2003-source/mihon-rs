package mikeyomibridge;

import static kotlinx.serialization.json.JsonElementKt.JsonPrimitive;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HexFormat;
import java.util.List;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonArray;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;
import okhttp3.Cookie;
import okhttp3.HttpUrl;

/** The browser process writes atomic snapshots. The worker publishes a complete new
 * set at startup and on reload, including to clients created before the sync. */
public final class WebViewSession {
    private static volatile List<WebViewSession> sessions = List.of();
    private final String domain;
    public final String userAgent;
    private final JsonArray seed;
    private final List<Cookie> cookies = new ArrayList<>();

    private static Path root() {
        String data = System.getenv("MIKEYOMI_DATA_DIR");
        return data == null || data.isBlank() ? null : Path.of(data, "webview");
    }

    private static Path sourceDir(String id) {
        if (id.isBlank()) throw new IllegalArgumentException("Missing source ID");
        return root().resolve(HexFormat.of().formatHex(id.getBytes(StandardCharsets.UTF_8)));
    }

    private static String field(JsonObject object, String key) {
        JsonElement value = object.get(key);
        return value instanceof JsonPrimitive ? ((JsonPrimitive) value).getContent() : "";
    }

    private static String domain(HttpUrl url) {
        String site = url.topPrivateDomain();
        return site == null ? url.host() : site;
    }

    static boolean belongsTo(String domain, String host) {
        return host.equals(domain) || host.endsWith("." + domain);
    }

    public static WebViewSession forUrl(HttpUrl url) {
        for (WebViewSession session : sessions) {
            if (belongsTo(session.domain, url.host())) return session;
        }
        return null;
    }

    /** Export ordinary Suwayomi cookies to the browser without putting credentials in argv. */
    static String browserSeed(HttpUrl url, List<Cookie> stored) {
        String domain = domain(url);
        List<JsonElement> items = new ArrayList<>();
        for (Cookie cookie : stored) {
            if (!belongsTo(domain, cookie.domain()) || cookie.expiresAt() <= System.currentTimeMillis()) continue;
            var fields = new java.util.LinkedHashMap<String, JsonElement>();
            fields.put("name", JsonPrimitive(cookie.name()));
            fields.put("value", JsonPrimitive(cookie.value()));
            fields.put("domain", JsonPrimitive((cookie.hostOnly() ? "" : ".") + cookie.domain()));
            fields.put("path", JsonPrimitive(cookie.path()));
            fields.put("secure", JsonPrimitive(cookie.secure()));
            fields.put("httpOnly", JsonPrimitive(cookie.httpOnly()));
            if (cookie.persistent()) fields.put("expires", JsonPrimitive(cookie.expiresAt() / 1000.0));
            if (cookie.sameSite() != null) fields.put("sameSite", JsonPrimitive(cookie.sameSite()));
            items.add(new JsonObject(fields));
        }
        return new JsonArray(items).toString();
    }

    public List<Cookie> matching(HttpUrl url) {
        long now = System.currentTimeMillis();
        return cookies.stream().filter(c -> c.expiresAt() > now && c.matches(url))
                .sorted(Comparator.comparingInt((Cookie c) -> c.path().length()).reversed())
                .toList();
    }

    private WebViewSession(JsonObject snapshot) {
        domain = field(snapshot, "domain");
        userAgent = field(snapshot, "userAgent");
        if (domain.isBlank() || userAgent.isBlank()) throw new IllegalArgumentException("Invalid session");
        seed = (JsonArray) snapshot.get("cookies");
        for (JsonElement element : seed) {
            JsonObject item = (JsonObject) element;
            String host = field(item, "domain");
            boolean shared = host.startsWith(".");
            if (shared) host = host.substring(1);
            if (!belongsTo(domain, host)) continue;
            Cookie.Builder builder = new Cookie.Builder().name(field(item, "name"))
                    .value(field(item, "value")).path(field(item, "path"));
            if (shared) builder.domain(host);
            else builder.hostOnlyDomain(host);
            if ("true".equals(field(item, "secure"))) builder.secure();
            if ("true".equals(field(item, "httpOnly"))) builder.httpOnly();
            if (item.containsKey("sameSite")) builder.sameSite(field(item, "sameSite"));
            if (item.containsKey("expires")) {
                builder.expiresAt((long) (Double.parseDouble(field(item, "expires")) * 1000));
            }
            cookies.add(builder.build());
        }
    }

    private static WebViewSession read(Path file) throws IOException {
        return new WebViewSession((JsonObject) Json.Default.parseToJsonElement(Files.readString(file)));
    }

    public static void reload() throws IOException {
        Path root = root();
        List<WebViewSession> loaded = new ArrayList<>();
        if (root != null && Files.isDirectory(root)) {
            try (var dirs = Files.list(root)) {
                List<Path> files = dirs.map(dir -> dir.resolve("session.json"))
                        .filter(Files::isRegularFile)
                        .sorted(Comparator.comparingLong((Path file) -> file.toFile().lastModified()).reversed())
                        .toList();
                for (Path file : files) {
                    try {
                        loaded.add(read(file));
                    } catch (IOException | RuntimeException error) {
                        System.err.println("[webview] Cannot load " + file + ": " + error.getClass().getSimpleName());
                    }
                }
            }
        }
        sessions = List.copyOf(loaded);
    }

    static void save(Path file, String domain, String agent, JsonArray cookies) throws IOException {
        String snapshot = "{\"domain\":" + CloudflareChallengeSolver.jsonQuote(domain)
                + ",\"userAgent\":" + CloudflareChallengeSolver.jsonQuote(agent)
                + ",\"cookies\":" + cookies + "}";
        Path temporary = Files.createTempFile(file.getParent(), "session-", ".tmp");
        try {
            Files.writeString(temporary, snapshot);
            Files.move(temporary, file, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
        } finally {
            Files.deleteIfExists(temporary);
        }
        System.err.println("[webview] Saved session to " + file);
    }

    public static void main(String[] args) throws Exception {
        if (root() == null) throw new IOException("Missing application data directory");
        if (args.length == 1 && args[0].equals("clear-all")) {
            clear(root());
        } else if (args.length == 2 && args[0].equals("clear")) {
            clear(sourceDir(args[1]));
        } else if (args.length == 3 && args[0].equals("open")) {
            HttpUrl url = HttpUrl.get(args[2]);
            Path dir = Files.createDirectories(sourceDir(args[1]));
            Path file = dir.resolve("session.json");
            String domain = domain(url);
            WebViewSession previous = Files.isRegularFile(file) ? read(file) : null;
            String input = new String(System.in.readAllBytes(), StandardCharsets.UTF_8);
            List<JsonElement> seed = new ArrayList<>();
            if (!input.isBlank()) seed.addAll((JsonArray) Json.Default.parseToJsonElement(input));
            if (previous != null && previous.domain.equals(domain)) {
                seed.addAll(previous.seed);
            }
            CloudflareChallengeSolver.interactive(url.toString(), domain, dir.resolve("profile"),
                    new JsonArray(seed), file);
        } else {
            throw new IllegalArgumentException("Invalid WebView command");
        }
    }

    private static void clear(Path dir) throws IOException {
        if (!Files.exists(dir)) return;
        try (var files = Files.walk(dir)) {
            for (Path file : files.sorted(Comparator.reverseOrder()).toList()) {
                Files.deleteIfExists(file);
            }
        }
    }
}
