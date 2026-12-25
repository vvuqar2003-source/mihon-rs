package mikeyomibridge;

import eu.kanade.tachiyomi.App;
import eu.kanade.tachiyomi.AppModuleKt;
import eu.kanade.tachiyomi.source.CatalogueSource;
import eu.kanade.tachiyomi.source.Source;
import eu.kanade.tachiyomi.source.SourceFactory;
import eu.kanade.tachiyomi.source.model.MangasPage;
import eu.kanade.tachiyomi.source.model.Page;
import eu.kanade.tachiyomi.source.model.SChapter;
import eu.kanade.tachiyomi.source.model.SManga;
import eu.kanade.tachiyomi.source.model.SMangaUpdate;
import eu.kanade.tachiyomi.network.NetworkHelper;
import eu.kanade.tachiyomi.source.online.HttpSource;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;
import kotlin.Unit;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlin.jvm.functions.Function1;
import kotlin.jvm.functions.Function2;
import kotlinx.coroutines.BuildersKt;
import kotlinx.coroutines.CoroutineScope;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;
import okhttp3.HttpUrl;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;
import org.jsoup.Jsoup;
import org.jsoup.nodes.Document;
import org.jsoup.nodes.Element;
import org.koin.core.KoinApplication;
import org.koin.core.context.DefaultContextExtKt;
import org.koin.core.definition.BeanDefinition;
import org.koin.core.definition.Kind;
import org.koin.core.instance.SingleInstanceFactory;
import org.koin.core.module.Module;
import org.koin.core.registry.ScopeRegistry;
import suwayomi.tachidesk.manga.impl.util.AndroidManifestParser;
import suwayomi.tachidesk.server.ApplicationDirs;
import suwayomi.tachidesk.server.ServerConfig;
import suwayomi.tachidesk.server.util.CEFManager;
import suwayomi.tachidesk.server.util.ConfigTypeRegistration;
import xyz.nulldev.androidcompat.AndroidCompat;
import xyz.nulldev.androidcompat.AndroidCompatInitializer;
import xyz.nulldev.androidcompat.AndroidCompatModuleKt;
import xyz.nulldev.androidcompat.webkit.KcefWebViewProvider;
import xyz.nulldev.ts.config.ConfigManagerModuleKt;
import xyz.nulldev.ts.config.GlobalConfigManager;

/**
 * Persistent worker that runs Mikeyomi/Keiyoushi extension jars on the embedded Suwayomi runtime
 * (Suwayomi-Server's AndroidCompat + source-api) without starting the Suwayomi web server.
 *
 * <p>Protocol: one JSON request per stdin line, one JSON response per stdout line:
 * {@code {"id":N,"cmd":"search","jar":"...","index":0,"query":"..."}} ->
 * {@code {"id":N,"ok":true,"result":...}} or {@code {"id":N,"ok":false,"error":"..."}}.
 * Commands: ping, shutdown, list, search, chapters, pages, fetch-image.
 */
public final class SuwayomiMain {
    private static final int MAX_PAGE_CACHE = 24;
    private static final String DEFAULT_MAIN_CLASS = "keiyoushi.source.Generated";
    private static final String META_SOURCE_CLASS = "tachiyomi.extension.class";
    private static final String META_SOURCE_FACTORY = "tachiyomi.extension.factory";

    /** Loaded extension jars and their source instances, keyed by canonical jar path. */
    private static final Map<String, CachedJar> JAR_CACHE = new HashMap<>();
    /** Page lists of recently opened chapters, so fetch-image does not re-run getPageList. */
    private static final LinkedHashMap<String, List<Page>> PAGE_CACHE =
            new LinkedHashMap<String, List<Page>>(32, 0.75f, true) {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, List<Page>> eldest) {
                    return size() > MAX_PAGE_CACHE;
                }
            };
    /**
     * Chapter memo ("extra" JSON such as mangaPath) returned by KeiSource extensions during the
     * chapter list call; getPageList needs it again when building the chapter URL. Falls back to
     * this cache when the caller could not send the memo back.
     */
    private static final LinkedHashMap<String, String> CHAPTER_MEMO_CACHE =
            new LinkedHashMap<String, String>(256, 0.75f, true) {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, String> eldest) {
                    return size() > 4096;
                }
            };

    private static boolean runtimeReady;

    private static final class CachedJar {
        final String canonicalPath;
        final long lastModified;
        final long length;
        final ExtensionClassLoader loader;
        final List<Source> sources;

        CachedJar(String canonicalPath, long lastModified, long length,
                ExtensionClassLoader loader, List<Source> sources) {
            this.canonicalPath = canonicalPath;
            this.lastModified = lastModified;
            this.length = length;
            this.loader = loader;
            this.sources = sources;
        }
    }

    private interface ThrowingSupplier<T> {
        T get() throws Throwable;
    }

    private interface SuspendCall {
        Object call(Continuation<?> continuation) throws Throwable;
    }

    private SuwayomiMain() {
    }

    public static void main(String[] args) {
        try {
            System.setOut(new PrintStream(
                    new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8));
            System.setErr(new PrintStream(
                    new FileOutputStream(FileDescriptor.err), true, StandardCharsets.UTF_8));
            if (args.length == 1 && (args[0].equals("--server") || args[0].equals("serve"))) {
                WebViewSession.reload();
                runServer();
                System.exit(0);
                return;
            }
            if (args.length < 2) {
                throw new IllegalArgumentException(
                        "usage: SuwayomiMain --server | SuwayomiMain <list|search|chapters|pages|fetch-image|fetch-url> ...");
            }
            String command = args[0];
            String jar = args[1];
            String result;
            switch (command) {
                case "list":
                    result = listJson(jar);
                    break;
                case "search":
                    result = searchJson(jar, Integer.parseInt(args[2]), args[3]);
                    break;
                case "popular":
                    result = popularJson(jar, Integer.parseInt(args[2]),
                            args.length > 3 ? Integer.parseInt(args[3]) : 1);
                    break;
                case "latest":
                    result = latestJson(jar, Integer.parseInt(args[2]),
                            args.length > 3 ? Integer.parseInt(args[3]) : 1);
                    break;
                case "chapters":
                    result = chaptersJson(jar, Integer.parseInt(args[2]), args[3], args.length > 4 ? args[4] : "");
                    break;
                case "pages":
                    result = pagesJson(jar, Integer.parseInt(args[2]), args[3], args.length > 4 ? args[4] : "");
                    break;
                case "fetch-image":
                    if (args.length < 7) {
                        throw new IllegalArgumentException(
                                "usage: SuwayomiMain fetch-image <jar> <index> <chapterUrl> <chapterName> <pageIndex> <outFile>");
                    }
                    result = fetchImageJson(jar, Integer.parseInt(args[2]), args[3], args[4],
                            Integer.parseInt(args[5]), args[6]);
                    break;
                case "fetch-url":
                    if (args.length < 3) {
                        throw new IllegalArgumentException(
                                "usage: SuwayomiMain fetch-url <url> <outFile>");
                    }
                    result = fetchUrlJson(args[1], args[2]);
                    break;
                case "manga-cover":
                    result = mangaCoverJson(jar, Integer.parseInt(args[2]), args[3]);
                    break;
                default:
                    throw new IllegalArgumentException("unknown command: " + command);
            }
            System.out.println(result);
            System.out.flush();
            System.exit(0);
        } catch (Throwable error) {
            System.err.println("ERROR: " + userMessage(error));
            if (System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null) {
                error.printStackTrace();
            }
            System.exit(1);
        }
    }

    /** Maps known runtime failures (e.g. Suwayomi's offscreen CEF captcha) to readable messages. */
    private static String userMessage(Throwable error) {
        Throwable cause = rootCause(error);
        String text = cause.toString();
        if (text.contains("Captcha needs interaction")) {
            return "Cloudflare Turnstile etkilesimli dogrulama istedi (checkbox). Suwayomi'nin offscreen CEF WebView'i "
                    + "bu dogrulamayi otomatik gecemedi; bu eklentinin sayfa listesi su an alinamiyor "
                    + "(arama ve bolum listesi calismaya devam eder).";
        }
        return text;
    }

    // ---------------------------------------------------------------- embedded Suwayomi runtime

    /**
     * Boots the Suwayomi AndroidCompat environment in-process: main Looper thread, config types
     * (ServerConfig), Koin modules (app + AndroidCompat), AndroidCompatInitializer and the App.
     * No Suwayomi web server or UI is started.
     */
    private static synchronized void ensureRuntime() throws Throwable {
        if (runtimeReady) {
            return;
        }
        Thread looperThread = new Thread(() -> {
            try {
                android.os.Looper.prepareMainLooper();
                android.os.Looper.loop();
            } catch (Throwable error) {
                System.err.println("[suwayomi] main looper stopped: " + error);
            }
        }, "mikeyomi-main-looper");
        looperThread.setDaemon(true);
        looperThread.start();
        Thread.sleep(150);

        ConfigTypeRegistration.INSTANCE.registerCustomTypes();
        GlobalConfigManager.INSTANCE.registerModule(
                ServerConfig.Companion.register(() -> GlobalConfigManager.INSTANCE.getConfig()));

        CaptchaOverlay.initFromEnv();
        final App app = new App();
        final KcefWebViewProvider.InitBrowserHandler browserHandler = new KcefWebViewProvider.InitBrowserHandler() {
            @Override
            public void init(KcefWebViewProvider provider) {
                // Called by Suwayomi's KcefWebViewProvider right before the offscreen CEF browser is
                // created. Suwayomi's own handler copies OkHttp cookies into CefCookieManager here.
                CaptchaOverlay.setProvider(provider);
                System.err.println("[suwayomi] offscreen CEF WebView browser initializing");
            }
        };
        Module extraModule = moduleWithSingles(
                new Class<?>[] {KcefWebViewProvider.InitBrowserHandler.class, ApplicationDirs.class},
                new Object[] {browserHandler, new ApplicationDirs()});
        DefaultContextExtKt.startKoin(new Function1<KoinApplication, Unit>() {
            @Override
            public Unit invoke(KoinApplication koinApp) {
                koinApp.modules(
                        AppModuleKt.createAppModule(app),
                        AndroidCompatModuleKt.androidCompatModule(),
                        ConfigManagerModuleKt.configManagerModule(),
                        extraModule);
                return Unit.INSTANCE;
            }
        });
        new AndroidCompatInitializer().init();
        // Replace Suwayomi's offscreen CEF WebView provider with the lightweight bridge provider:
        // captcha pages only need their HTML/params and JavaScript bridge, which RealBrowserCaptcha
        // solves in a hidden stock browser. This avoids loading CEF and its 80-130 MB helper
        // processes entirely.
        android.webkit.WebView.setProviderFactory(
                new xyz.nulldev.androidcompat.CallableArgument<android.webkit.WebView, android.webkit.WebViewProvider>() {
                    @Override
                    public android.webkit.WebViewProvider call(android.webkit.WebView view) {
                        return LightWebViewProvider.create(view);
                    }
                });
        new AndroidCompat().startApp(app);
        // NOTE: the interactive WebView captcha overlay (CEF frame streaming to the egui window +
        // clicks back via DevTools, see CaptchaOverlay/captcha.rs) is wired up but not activated yet:
        // TachiyomiX's overlay controller replacement (keiyoushi.c.a_0) is not picked up by the
        // extension loader yet. Keep the fake Activity off so interactive captchas fail fast with
        // the readable "Captcha needs interaction..." message instead of crashing in stub UI code.
        runtimeReady = true;
    }

    /**
     * When the mikeyomi window is connected as a captcha UI client, an Activity must be reported as
     * "resumed" so TachiyomiX's captcha overlay (which shows the WebView for interactive Turnstile
     * challenges) accepts the foreground Activity instead of failing with "Captcha needs interaction,
     * but the app isn't in the foreground". We register a fake Activity through the Application's
     * own lifecycle callbacks (ActivityTracker listens to registerActivityLifecycleCallbacks).
     */
    private static void startCaptchaActivityTracker(final App app) {
        try {
            android.app.Activity.embeddedContext = app;
            final android.app.Activity fakeActivity = new android.app.Activity();
            final Method[] dispatch = new Method[1];
            Method found = findMethod(app.getClass(), "dispatchActivityResumed", new Class[] {android.app.Activity.class});
            if (found != null) {
                found.setAccessible(true);
                dispatch[0] = found;
            }
            Thread thread = new Thread(() -> {
                while (true) {
                    try {
                        if (dispatch[0] != null) {
                            dispatch[0].invoke(app, fakeActivity);
                        } else {
                            dispatchActivityCallbacks(app, fakeActivity);
                        }
                    } catch (Throwable ignored) {
                        // retry on the next tick
                    }
                    try {
                        Thread.sleep(300);
                    } catch (InterruptedException interrupted) {
                        return;
                    }
                }
            }, "mikeyomi-captcha-activity");
            thread.setDaemon(true);
            thread.start();
        } catch (Throwable error) {
            System.err.println("[captcha] activity tracker setup failed: " + error);
        }
    }

    private static void dispatchActivityCallbacks(Object app, android.app.Activity activity) throws Exception {
        Field field = findFieldIn(app.getClass(), "mActivityLifecycleCallbacks");
        if (field == null) {
            return;
        }
        field.setAccessible(true);
        Object value = field.get(app);
        if (!(value instanceof java.util.Collection)) {
            return;
        }
        java.util.List<Object> snapshot;
        synchronized (value) {
            snapshot = new ArrayList<>((java.util.Collection<?>) value);
        }
        for (Object callback : snapshot) {
            Method resumed = findMethod(callback.getClass(), "onActivityResumed", new Class[] {android.app.Activity.class});
            if (resumed != null) {
                resumed.setAccessible(true);
                try {
                    resumed.invoke(callback, activity);
                } catch (Throwable ignored) {
                    // ignore individual callback failures
                }
            }
        }
    }

    private static Field findFieldIn(Class<?> type, String name) {
        for (Class<?> current = type; current != null; current = current.getSuperclass()) {
            try {
                return current.getDeclaredField(name);
            } catch (NoSuchFieldException ignored) {
                // keep looking up
            }
        }
        return null;
    }

    private static volatile boolean cefInitialized;

    /**
     * Lazily wires Suwayomi's CEF (Chromium Embedded Framework) manager, the engine behind the
     * offscreen WebView that extensions use for interactive captcha pages (Cloudflare Turnstile
     * etc.). Called before a chapter's page list is requested because that is the only place an
     * extension may construct a WebView. CEFManager.init() sets CefHelper.requestStart and
     * prepares the CEF binaries under &lt;dataRoot&gt;/bin/kcef (downloaded/extracted in the
     * background on first use); CEF itself starts when a WebView is actually created.
     */
    private static void ensureCef() {
        if (cefInitialized) {
            return;
        }
        synchronized (SuwayomiMain.class) {
            if (cefInitialized) {
                return;
            }
            try {
                CEFManager.INSTANCE.init();
                // CEFManager.init() launches a coroutine that installs CefHelper.requestStart; give
                // it a moment so a WebView created right away cannot race the default no-op hook.
                Thread.sleep(500);
            } catch (Throwable error) {
                System.err.println("[suwayomi] CEFManager init failed: " + error);
            }
            cefInitialized = true;
        }
    }

    /**
     * Builds a Koin module with singleton definitions from plain Java. Kotlin's reified
     * Module.single{} DSL cannot be called from Java, so this mirrors what the inlined Kotlin
     * call-site does: BeanDefinition(Singleton, root scope) -> SingleInstanceFactory -> index.
     */
    @SuppressWarnings({"unchecked", "rawtypes"})
    private static Module moduleWithSingles(Class<?>[] types, Object[] instances) {
        Module module = new Module(false);
        for (int i = 0; i < types.length; i++) {
            final Object instance = instances[i];
            Function2 definition = (scope, params) -> instance;
            BeanDefinition bean = new BeanDefinition(
                    ScopeRegistry.Companion.getRootScopeQualifier(),
                    kotlin.jvm.JvmClassMappingKt.getKotlinClass(types[i]),
                    null,
                    definition,
                    Kind.Singleton,
                    Collections.emptyList(),
                    false);
            SingleInstanceFactory factory = new SingleInstanceFactory(bean);
            module.indexPrimaryType(factory);
        }
        return module;
    }

    // ---------------------------------------------------------------- persistent server

    private static void runServer() throws Exception {
        PrintStream protocol = new PrintStream(
                new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        // Extension code (and Suwayomi's own loggers) may print to System.out; keep stdout clean.
        System.setOut(System.err);
        BufferedReader reader = new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
        String line;
        while ((line = reader.readLine()) != null) {
            line = line.trim();
            if (line.isEmpty()) {
                continue;
            }
            String idRaw = "0";
            try {
                JsonObject request = (JsonObject) Json.Default.parseToJsonElement(line);
                String rawId = field(request, "id");
                if (!rawId.isEmpty()) {
                    idRaw = rawId;
                }
                String command = field(request, "cmd");
                String result;
                switch (command) {
                    case "webview-seed":
                        NetworkHelper network = runtimeReady
                                ? org.koin.java.KoinJavaComponent.get(NetworkHelper.class) : null;
                        result = runtimeReady
                                ? WebViewSession.browserSeed(HttpUrl.get(field(request, "url")),
                                        network.getCookieStore().getStoredCookies())
                                : "[]";
                        break;
                    case "reload-webview":
                        WebViewSession.reload();
                        result = "true";
                        break;
                    case "ping":
                        result = "{\"pong\":true}";
                        break;
                    case "gc":
                        System.gc();
                        Thread.sleep(20);
                        result = "{\"trimmed\":true}";
                        break;
                    case "shutdown":
                        protocol.println("{\"id\":" + idRaw + ",\"ok\":true,\"result\":null}");
                        protocol.flush();
                        return;
                    case "list":
                        result = listJson(field(request, "jar"));
                        break;
                    case "search":
                        result = searchJson(field(request, "jar"), intField(request, "index"),
                                field(request, "query"));
                        break;
                    case "popular":
                        result = popularJson(field(request, "jar"), intField(request, "index"),
                                intField(request, "page"));
                        break;
                    case "latest":
                        result = latestJson(field(request, "jar"), intField(request, "index"),
                                intField(request, "page"));
                        break;
                    case "chapters":
                        result = chaptersJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "title"));
                        break;
                    case "pages":
                        result = pagesJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "name"),
                                field(request, "memo"));
                        break;
                    case "fetch-image":
                        result = fetchImageJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "name"), intField(request, "page"),
                                field(request, "outFile"), field(request, "memo"));
                        break;
                    case "fetch-url":
                        result = fetchUrlJson(field(request, "url"), field(request, "outFile"));
                        break;
                    case "manga-cover":
                        result = mangaCoverJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"));
                        break;
                    default:
                        throw new IllegalArgumentException("unknown command: " + command);
                }
                protocol.println("{\"id\":" + idRaw + ",\"ok\":true,\"result\":" + result + "}");
            } catch (Throwable error) {
                protocol.println("{\"id\":" + idRaw + ",\"ok\":false,\"error\":"
                        + json(userMessage(error)) + "}");
            }
            protocol.flush();
        }
        System.exit(0);
    }

    private static String field(JsonObject request, String key) {
        JsonElement element = request.get(key);
        if (element == null) {
            return "";
        }
        return ((JsonPrimitive) element).getContent();
    }

    private static int intField(JsonObject request, String key) {
        String value = field(request, key);
        if (value.isEmpty()) {
            throw new IllegalArgumentException("missing field: " + key);
        }
        return Integer.parseInt(value.trim());
    }

    // ---------------------------------------------------------------- commands (JSON builders)

    private static String listJson(String jarPath) throws Throwable {
        List<Source> sources = jarAt(jarPath).sources;
        StringBuilder out = new StringBuilder("[");
        for (int i = 0; i < sources.size(); i++) {
            Source source = sources.get(i);
            if (i > 0) {
                out.append(',');
            }
            String baseUrl = "";
            if (source instanceof HttpSource) {
                try {
                    baseUrl = nullToEmpty(((HttpSource) source).getBaseUrl());
                } catch (Throwable ignored) {
                    // keep empty
                }
            }
            out.append("{\"index\":").append(i)
                    .append(",\"name\":").append(json(nullToEmpty(source.getName())))
                    .append(",\"lang\":").append(json(nullToEmpty(source.getLang())))
                    .append(",\"baseUrl\":").append(json(baseUrl))
                    .append(",\"id\":").append(safeId(source))
                    .append('}');
        }
        out.append(']');
        return out.toString();
    }

    private static String searchJson(String jarPath, int index, String query) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        final Source source = sourceIn(cached, index);
        if (!(source instanceof CatalogueSource)) {
            throw new IllegalArgumentException("source is not a catalogue source: " + source.getName());
        }
        final CatalogueSource catalogue = (CatalogueSource) source;
        MangasPage page = withLoader(cached, () -> (MangasPage) runSuspend(
                cont -> catalogue.getSearchManga(1, query == null ? "" : query, catalogue.getFilterList(), (Continuation) cont)));
        return mangasPageJson(source, page);
    }

    private static String popularJson(String jarPath, int index, int pageNumber) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        final Source source = sourceIn(cached, index);
        if (!(source instanceof CatalogueSource)) {
            throw new IllegalArgumentException("source is not a catalogue source: " + source.getName());
        }
        final CatalogueSource catalogue = (CatalogueSource) source;
        final int page = pageNumber <= 0 ? 1 : pageNumber;
        MangasPage result = withLoader(cached, () -> (MangasPage) runSuspend(
                cont -> catalogue.getPopularManga(page, (Continuation) cont)));
        return mangasPageJson(source, result);
    }

    private static String latestJson(String jarPath, int index, int pageNumber) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        final Source source = sourceIn(cached, index);
        if (!(source instanceof CatalogueSource)) {
            throw new IllegalArgumentException("source is not a catalogue source: " + source.getName());
        }
        final CatalogueSource catalogue = (CatalogueSource) source;
        final int page = pageNumber <= 0 ? 1 : pageNumber;
        MangasPage result = withLoader(cached, () -> (MangasPage) runSuspend(
                cont -> catalogue.getLatestUpdates(page, (Continuation) cont)));
        return mangasPageJson(source, result);
    }

    private static String mangasPageJson(Source source, MangasPage page) {
        List<SManga> mangas = page == null ? Collections.emptyList() : page.getMangas();
        StringBuilder out = new StringBuilder("[");
        int count = 0;
        for (SManga manga : mangas) {
            if (manga == null) {
                continue;
            }
            if (count++ > 0) {
                out.append(',');
            }
            out.append("{\"title\":").append(json(nullToEmpty(manga.getTitle())))
                    .append(",\"url\":").append(json(nullToEmpty(manga.getUrl())))
                    .append(",\"author\":").append(json(firstNonEmpty(manga.getAuthor(), manga.getArtist())))
                    .append(",\"thumbnail\":").append(json(absoluteAssetUrl(source, manga.getThumbnail_url())))
                    .append('}');
        }
        out.append(']');
        return out.toString();
    }

    /**
     * Extracts a manga cover from the source's detail page HTML (og:image / twitter:image / common
     * cover selectors). Used as a generic fallback when an extension's list/detail parser returns
     * no thumbnail (site markup drift) and lazily for catalog items without a thumbnail.
     */
    private static String coverFromPage(Source source, String pageUrl) {
        try {
            if (pageUrl == null || pageUrl.trim().isEmpty()) {
                return "";
            }
            String url = absoluteAssetUrl(source, pageUrl);
            HttpUrl parsed = HttpUrl.parse(url);
            if (parsed == null) {
                return "";
            }
            OkHttpClient client = clientOf(source);
            Request.Builder builder = new Request.Builder().url(parsed);
            applySourceHeaders(source, builder);
            try (Response response = client.newCall(builder.build()).execute()) {
                if (!response.isSuccessful() || response.body() == null) {
                    return "";
                }
                String contentType = response.header("Content-Type", "");
                if (contentType != null && !contentType.isEmpty()
                        && !contentType.toLowerCase(java.util.Locale.ROOT).contains("html")) {
                    return "";
                }
                String html = response.body().string();
                Document doc = Jsoup.parse(html, parsed.toString());
                String[] metaSelectors = {
                        "meta[property=og:image]", "meta[name=og:image]",
                        "meta[name=twitter:image]", "meta[property=twitter:image]",
                        "meta[property=og:image:url]", "link[rel=image_src]"
                };
                for (String selector : metaSelectors) {
                    Element element = doc.selectFirst(selector);
                    if (element == null) {
                        continue;
                    }
                    String raw = "link".equals(element.tagName()) ? element.attr("href") : element.attr("content");
                    String resolved = resolveAssetUrl(source, parsed.toString(), raw);
                    if (!resolved.isEmpty()) {
                        return resolved;
                    }
                }
                String[] imageSelectors = {
                        "img[alt*=kapak]", "img[alt*=Kapak]", "img[alt*=cover]",
                        "img[alt*=Cover]", ".manga-detail__cover img", ".summary_image img",
                        ".detail-cover img", ".serie-cover img", ".cover img"
                };
                for (String selector : imageSelectors) {
                    Element element = doc.selectFirst(selector);
                    if (element == null) {
                        continue;
                    }
                    String raw = firstNonEmpty(element.attr("src"), firstNonEmpty(
                            element.attr("data-src"), element.attr("data-lazy-src")));
                    String resolved = resolveAssetUrl(source, parsed.toString(), raw);
                    if (!resolved.isEmpty()) {
                        return resolved;
                    }
                }
            }
        } catch (Throwable ignored) {
            // fallback is best effort
        }
        return "";
    }

    private static String mangaCoverJson(String jarPath, int index, String mangaUrl) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        Source source = sourceIn(cached, index);
        String thumbnail = withLoader(cached, () -> coverFromPage(source, mangaUrl));
        return "{\"thumbnail\":" + json(thumbnail) + "}";
    }

    private static void applySourceHeaders(Source source, Request.Builder builder) {
        try {
            Method headers = findMethod(source.getClass(), "getHeaders", new Class[0]);
            if (headers != null) {
                headers.setAccessible(true);
                Object value = headers.invoke(source);
                if (value instanceof okhttp3.Headers) {
                    builder.headers((okhttp3.Headers) value);
                }
            }
        } catch (Throwable ignored) {
            // no headers available
        }
    }

    private static String resolveAssetUrl(Source source, String pageUrl, String raw) {
        if (raw == null) {
            return "";
        }
        String value = raw.trim();
        if (value.isEmpty() || value.startsWith("data:") || value.startsWith("javascript:")) {
            return "";
        }
        if (value.startsWith("http://") || value.startsWith("https://")) {
            return value;
        }
        if (value.startsWith("//")) {
            return "https:" + value;
        }
        try {
            return new URL(new URL(pageUrl), value).toString();
        } catch (Throwable ignored) {
            return absoluteAssetUrl(source, value);
        }
    }

    private static String chaptersJson(String jarPath, int index, String mangaUrl, String title) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        final Source source = sourceIn(cached, index);
        final SManga manga = SManga.Companion.create();
        manga.setUrl(mangaUrl == null ? "" : mangaUrl);
        manga.setTitle(title == null ? "" : title);
        SMangaUpdate update = withLoader(cached, () -> (SMangaUpdate) runSuspend(
                cont -> source.getMangaUpdate(manga, new ArrayList<SChapter>(), true, true, (Continuation) cont)));
        SManga updated = update == null || update.getManga() == null ? manga : update.getManga();
        List<SChapter> chapters = update == null || update.getChapters() == null
                ? Collections.emptyList()
                : update.getChapters();
        String updatedThumbnail = absoluteAssetUrl(source, updated.getThumbnail_url());
        if (updatedThumbnail.isEmpty()) {
            String pageUrl = firstNonEmpty(updated.getUrl(), mangaUrl);
            try {
                updatedThumbnail = withLoader(cached, () -> coverFromPage(source, pageUrl));
            } catch (Throwable ignored) {
                updatedThumbnail = "";
            }
        }
        StringBuilder out = new StringBuilder("{\"manga\":{");
        out.append("\"title\":").append(json(nullToEmpty(updated.getTitle())))
                .append(",\"author\":").append(json(firstNonEmpty(updated.getAuthor(), updated.getArtist())))
                .append(",\"artist\":").append(json(nullToEmpty(updated.getArtist())))
                .append(",\"description\":").append(json(nullToEmpty(updated.getDescription())))
                .append(",\"thumbnail\":").append(json(updatedThumbnail))
                .append(",\"status\":").append(updated.getStatus())
                .append("},\"chapters\":[");
        int count = 0;
        for (SChapter chapter : chapters) {
            if (chapter == null) {
                continue;
            }
            if (count++ > 0) {
                out.append(',');
            }
            String chapterUrl = nullToEmpty(chapter.getUrl());
            JsonObject memo = chapter.getMemo();
            String memoJson = memo == null ? "" : memo.toString();
            if (!memoJson.isEmpty() && !"null".equals(memoJson)) {
                CHAPTER_MEMO_CACHE.put(cached.canonicalPath + "#" + index + "#" + chapterUrl, memoJson);
            } else {
                memoJson = "{}";
            }
            out.append("{\"name\":").append(json(nullToEmpty(chapter.getName())))
                    .append(",\"url\":").append(json(chapterUrl))
                    .append(",\"number\":").append(json(chapterNumber(chapter)))
                    .append(",\"volume\":").append(json(chapterVolume(chapter)))
                    .append(",\"memo\":").append(memoJson)
                    .append('}');
        }
        out.append("]}");
        return out.toString();
    }

    private static String pagesJson(String jarPath, int index, String chapterUrl, String chapterName) throws Throwable {
        return pagesJson(jarPath, index, chapterUrl, chapterName, "");
    }

    private static String pagesJson(String jarPath, int index, String chapterUrl, String chapterName,
            String chapterMemo) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        List<Page> pages = pagesOf(cached, index, chapterUrl, chapterName, chapterMemo);
        Source source = sourceIn(cached, index);
        StringBuilder out = new StringBuilder("[");
        int count = 0;
        for (Page page : pages) {
            String imageUrl = page.getImageUrl();
            if (imageUrl == null || imageUrl.isEmpty()) {
                continue;
            }
            if (imageUrl.startsWith("/")) {
                // Sources such as MangaDex keep a relative path in imageUrl and build the full
                // mirror URL in imageRequest(page); print the absolute URL when we can ask them.
                try {
                    imageUrl = withLoader(cached, () -> imageRequestOf(source, page)).url().toString();
                } catch (Throwable ignored) {
                    // keep the raw path
                }
            }
            if (count++ > 0) {
                out.append(',');
            }
            out.append(json(imageUrl));
        }
        out.append(']');
        return out.toString();
    }

    /** Fetches an arbitrary source asset (e.g. manga cover thumbnail) with cookies, User-Agent
     *  and the Cloudflare solver from NetworkHelper's shared OkHttp client. */
    private static String fetchUrlJson(String url, String outFile) throws Throwable {
        if (url == null || url.isEmpty()) {
            throw new IllegalArgumentException("missing url");
        }
        ensureRuntime();
        NetworkHelper helper = org.koin.java.KoinJavaComponent.get(NetworkHelper.class);
        OkHttpClient client = helper.getClient();
        Request request = new Request.Builder()
                .url(url)
                .header("Accept", "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8")
                .build();
        Response response = client.newCall(request).execute();
        if (!response.isSuccessful() && response.code() != 404) {
            // Some CDNs/hotlink guards reject requests without a same-site Referer. Retry once
            // with the URL origin as Referer before giving up.
            HttpUrl parsed = response.request().url();
            int code = response.code();
            response.close();
            String referer = parsed.scheme() + "://" + parsed.host() + "/";
            Request retry = request.newBuilder().header("Referer", referer).build();
            response = client.newCall(retry).execute();
            if (!response.isSuccessful()) {
                int retryCode = response.code();
                response.close();
                throw new IllegalStateException("HTTP " + (retryCode == code ? code : code + "/" + retryCode)
                        + " for " + parsed);
            }
        }
        try (Response done = response) {
            if (!done.isSuccessful()) {
                throw new IllegalStateException("HTTP " + done.code() + " for "
                        + done.request().url());
            }
            byte[] bytes = done.body() == null ? new byte[0] : done.body().bytes();
            Path out = Paths.get(outFile).toAbsolutePath();
            if (out.getParent() != null) {
                Files.createDirectories(out.getParent());
            }
            Files.write(out, bytes);
            return "{\"bytes\":" + bytes.length
                    + ",\"url\":" + json(done.request().url().toString())
                    + ",\"contentType\":" + json(done.header("Content-Type", ""))
                    + ",\"path\":" + json(out.toString()) + "}";
        }
    }

    private static String fetchImageJson(String jarPath, int index, String chapterUrl, String chapterName,
            int pageIndex, String outFile) throws Throwable {
        return fetchImageJson(jarPath, index, chapterUrl, chapterName, pageIndex, outFile, "");
    }

    private static String fetchImageJson(String jarPath, int index, String chapterUrl, String chapterName,
            int pageIndex, String outFile, String chapterMemo) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        List<Page> pages = pagesOf(cached, index, chapterUrl, chapterName, chapterMemo);
        if (pageIndex < 0 || pageIndex >= pages.size()) {
            throw new IllegalArgumentException("page index out of range: " + pageIndex
                    + " (chapter has " + pages.size() + " pages)");
        }
        final Source source = sourceIn(cached, index);
        final Page page = pages.get(pageIndex);
        final Request request = withLoader(cached, () -> imageRequestOf(source, page));
        OkHttpClient client = clientOf(source);
        try (Response response = withLoader(cached, () -> client.newCall(request).execute())) {
            if (!response.isSuccessful()) {
                throw new IllegalStateException("image request failed: HTTP " + response.code()
                        + " for " + response.request().url());
            }
            byte[] bytes = response.body() == null ? new byte[0] : response.body().bytes();
            Path out = Paths.get(outFile).toAbsolutePath();
            if (out.getParent() != null) {
                Files.createDirectories(out.getParent());
            }
            Files.write(out, bytes);
            return "{\"bytes\":" + bytes.length
                    + ",\"url\":" + json(response.request().url().toString())
                    + ",\"contentType\":" + json(response.header("Content-Type", ""))
                    + ",\"path\":" + json(out.toString()) + "}";
        }
    }

    // ---------------------------------------------------------------- extension jars and pages

    /** Returns the cached jar entry, (re)loading it when the jar file is new or has changed. */
    private static CachedJar jarAt(String jarPath) throws Throwable {
        ensureRuntime();
        File file = new File(jarPath);
        if (!file.isFile()) {
            throw new IllegalArgumentException("extension jar not found: " + jarPath);
        }
        String key = file.getCanonicalPath();
        long modified = file.lastModified();
        long length = file.length();
        CachedJar cached = JAR_CACHE.get(key);
        if (cached != null && cached.lastModified == modified && cached.length == length) {
            return cached;
        }
        if (cached != null) {
            try {
                cached.loader.close();
            } catch (Throwable ignored) {
                // best effort
            }
            JAR_CACHE.remove(key);
            PAGE_CACHE.clear();
        }
        ExtensionClassLoader loader = new ExtensionClassLoader(
                new URL[] {file.toURI().toURL()}, SuwayomiMain.class.getClassLoader());
        List<Source> sources;
        try {
            String className = mainClassName(file);
            Object instance;
            try {
                instance = instantiate(loader, className);
            } catch (ClassNotFoundException missing) {
                if (DEFAULT_MAIN_CLASS.equals(className)) {
                    throw missing;
                }
                instance = instantiate(loader, DEFAULT_MAIN_CLASS);
            }
            sources = sourcesOf(instance);
        } catch (Throwable error) {
            try {
                loader.close();
            } catch (Throwable ignored) {
                // best effort
            }
            throw error;
        }
        cached = new CachedJar(key, modified, length, loader, sources);
        JAR_CACHE.put(key, cached);
        return cached;
    }

    /** Main class from AndroidManifest metadata (tachiyomi.extension.class/factory), like Suwayomi. */
    private static String mainClassName(File jar) {
        try (ZipFile zip = new ZipFile(jar)) {
            ZipEntry entry = zip.getEntry("AndroidManifest.xml");
            if (entry != null) {
                AndroidManifestParser.AndroidManifest manifest;
                try (InputStream input = zip.getInputStream(entry)) {
                    manifest = AndroidManifestParser.INSTANCE.parse(input);
                }
                AndroidManifestParser.Application application = manifest.getApplication();
                if (application != null) {
                    String factory = null;
                    for (AndroidManifestParser.MetaData meta : application.getMetaData()) {
                        if (meta == null || meta.getName() == null || meta.getValue() == null) {
                            continue;
                        }
                        if (META_SOURCE_CLASS.equals(meta.getName())) {
                            return resolveClassName(manifest.getPackageName(), meta.getValue());
                        }
                        if (META_SOURCE_FACTORY.equals(meta.getName())) {
                            factory = meta.getValue();
                        }
                    }
                    if (factory != null && !factory.trim().isEmpty()) {
                        return resolveClassName(manifest.getPackageName(), factory);
                    }
                }
            }
        } catch (Throwable error) {
            System.err.println("[suwayomi] manifest class lookup failed for " + jar.getName() + ": " + error);
        }
        return DEFAULT_MAIN_CLASS;
    }

    private static String resolveClassName(String pkgName, String value) {
        String className = value == null ? "" : value.trim();
        if (className.startsWith(".")) {
            className = nullToEmpty(pkgName) + className;
        }
        return className.isEmpty() ? DEFAULT_MAIN_CLASS : className;
    }

    private static Object instantiate(ClassLoader loader, String className) throws Throwable {
        ClassLoader previous = Thread.currentThread().getContextClassLoader();
        Thread.currentThread().setContextClassLoader(loader);
        try {
            Class<?> type = Class.forName(className, true, loader);
            return type.getDeclaredConstructor().newInstance();
        } catch (InvocationTargetException error) {
            throw error.getCause() == null ? error : error.getCause();
        } finally {
            Thread.currentThread().setContextClassLoader(previous);
        }
    }

    private static List<Source> sourcesOf(Object instance) {
        List<Source> sources = new ArrayList<>();
        if (instance instanceof SourceFactory) {
            List<?> created = ((SourceFactory) instance).createSources();
            if (created != null) {
                for (Object item : created) {
                    if (item instanceof Source) {
                        sources.add((Source) item);
                    }
                }
            }
        } else if (instance instanceof Source) {
            sources.add((Source) instance);
        } else {
            throw new IllegalStateException("Unknown source class type: "
                    + (instance == null ? "null" : instance.getClass().getName()));
        }
        return sources;
    }

    private static Source sourceIn(CachedJar cached, int index) {
        if (index < 0 || index >= cached.sources.size()) {
            throw new IllegalArgumentException("source index out of range: " + index);
        }
        return cached.sources.get(index);
    }

    /**
     * Page list of a chapter, keeping only pages that have a resolvable image URL. Cached per
     * (jar, source, chapter) so repeated page loads and fetch-image reuse the same Page objects.
     */
    private static List<Page> pagesOf(CachedJar cached, int index, String chapterUrl, String chapterName)
            throws Throwable {
        return pagesOf(cached, index, chapterUrl, chapterName, "");
    }

    private static List<Page> pagesOf(CachedJar cached, int index, String chapterUrl, String chapterName,
            String chapterMemo) throws Throwable {
        final Source source = sourceIn(cached, index);
        final String name = chapterName == null ? "" : chapterName;
        final String url = chapterUrl == null ? "" : chapterUrl;
        String memo = chapterMemo == null ? "" : chapterMemo.trim();
        String memoLookup = cached.canonicalPath + "#" + index + "#" + url;
        if (memo.isEmpty() || "{}".equals(memo)) {
            String cachedMemo = CHAPTER_MEMO_CACHE.get(memoLookup);
            if (cachedMemo != null && !cachedMemo.isEmpty()) {
                memo = cachedMemo;
            }
        }
        String key = cached.canonicalPath + "#" + index + "#" + name + "#" + url + "#" + memo;
        List<Page> hit = PAGE_CACHE.get(key);
        if (hit != null) {
            return hit;
        }
        // CEF is not used: captcha WebViews are handled by LightWebViewProvider + RealBrowserCaptcha.
        final SChapter chapter = SChapter.Companion.create();
        chapter.setUrl(url);
        chapter.setName(name);
        if (!memo.isEmpty() && !"{}".equals(memo)) {
            try {
                JsonElement memoElement = Json.Default.parseToJsonElement(memo);
                if (memoElement instanceof JsonObject) {
                    chapter.setMemo((JsonObject) memoElement);
                }
            } catch (Throwable ignored) {
                // malformed memo: let the source report its own error
            }
        }
        Object result = withLoader(cached, () -> runSuspend(
                cont -> source.getPageList(chapter, (Continuation) cont)));
        List<?> raw = result instanceof List ? (List<?>) result : Collections.emptyList();
        List<Page> pages = new ArrayList<>();
        for (Object item : raw) {
            if (!(item instanceof Page)) {
                continue;
            }
            final Page page = (Page) item;
            String imageUrl = page.getImageUrl();
            if ((imageUrl == null || imageUrl.isEmpty()) && source instanceof HttpSource) {
                Object resolved = withLoader(cached, () -> runSuspend(
                        cont -> ((HttpSource) source).getImageUrl(page, (Continuation) cont)));
                if (resolved instanceof String) {
                    imageUrl = (String) resolved;
                    if (!imageUrl.isEmpty()) {
                        page.setImageUrl(imageUrl);
                    }
                }
            }
            if (imageUrl == null || imageUrl.isEmpty()) {
                continue;
            }
            pages.add(page);
        }
        PAGE_CACHE.put(key, pages);
        return pages;
    }

    private static Request imageRequestOf(Object source, Page page) throws Throwable {
        Method method = findMethod(source.getClass(), "imageRequest", new Class[] {Page.class});
        if (method != null) {
            method.setAccessible(true);
            try {
                Object value = method.invoke(source, page);
                if (value instanceof Request) {
                    return (Request) value;
                }
            } catch (InvocationTargetException error) {
                throw error.getCause() == null ? error : error.getCause();
            }
        }
        String imageUrl = page.getImageUrl();
        if (imageUrl == null || imageUrl.isEmpty()) {
            throw new IllegalStateException("page has no image URL and source has no imageRequest(Page)");
        }
        if (imageUrl.startsWith("/") && source instanceof HttpSource) {
            imageUrl = nullToEmpty(((HttpSource) source).getBaseUrl()) + imageUrl;
        }
        Request.Builder builder = new Request.Builder().url(imageUrl);
        if (source instanceof Source) {
            applySourceHeaders((Source) source, builder);
        }
        return builder.build();
    }

    private static OkHttpClient clientOf(Object source) {
        if (source instanceof HttpSource) {
            return ((HttpSource) source).getClient();
        }
        throw new IllegalStateException("source has no HTTP client: " + source.getClass().getName());
    }

    // ---------------------------------------------------------------- coroutines / reflection helpers

    private static Object runSuspend(SuspendCall body) throws Throwable {
        Function2<CoroutineScope, Continuation<? super Object>, Object> block = (scope, cont) -> {
            try {
                return body.call(cont);
            } catch (Throwable error) {
                return sneakyThrow(error);
            }
        };
        return BuildersKt.runBlocking(EmptyCoroutineContext.INSTANCE, block);
    }

    private static <T> T withLoader(CachedJar cached, ThrowingSupplier<T> action) throws Throwable {
        ClassLoader previous = Thread.currentThread().getContextClassLoader();
        Thread.currentThread().setContextClassLoader(cached.loader);
        try {
            return action.get();
        } finally {
            Thread.currentThread().setContextClassLoader(previous);
        }
    }

    @SuppressWarnings("unchecked")
    private static <T extends Throwable> Object sneakyThrow(Throwable error) throws T {
        throw (T) error;
    }

    private static Method findMethod(Class<?> type, String name, Class<?>[] parameterTypes) {
        for (Class<?> current = type; current != null; current = current.getSuperclass()) {
            try {
                Method method = current.getDeclaredMethod(name, parameterTypes);
                method.setAccessible(true);
                return method;
            } catch (NoSuchMethodException ignored) {
                // keep looking up the hierarchy
            }
        }
        for (Method method : type.getMethods()) {
            if (method.getName().equals(name) && java.util.Arrays.equals(method.getParameterTypes(), parameterTypes)) {
                method.setAccessible(true);
                return method;
            }
        }
        return null;
    }

    private static long safeId(Source source) {
        try {
            return source.getId();
        } catch (Throwable ignored) {
            return 0L;
        }
    }

    // ---------------------------------------------------------------- model helpers

    private static String chapterNumber(SChapter chapter) {
        try {
            Method method = findMethod(chapter.getClass(), "getNumber", new Class[0]);
            if (method != null) {
                Object number = method.invoke(chapter);
                if (number instanceof String && !((String) number).isEmpty() && !"nan".equals(number)) {
                    return (String) number;
                }
            }
        } catch (Throwable ignored) {
            // fall through to chapter_number
        }
        try {
            float value = chapter.getChapter_number();
            if (!Float.isNaN(value) && value >= 0f) {
                if (value == (long) value) {
                    return String.valueOf((long) value);
                }
                return String.valueOf(value);
            }
        } catch (Throwable ignored) {
            // unknown
        }
        return "";
    }

    private static String chapterVolume(SChapter chapter) {
        try {
            Method method = findMethod(chapter.getClass(), "getVolume", new Class[0]);
            if (method != null) {
                Object volume = method.invoke(chapter);
                if (volume instanceof String && !((String) volume).isEmpty() && !"nan".equals(volume)) {
                    return (String) volume;
                }
            }
        } catch (Throwable ignored) {
            // unknown
        }
        return "";
    }

    private static String firstNonEmpty(String first, String second) {
        if (first != null && !first.isEmpty()) {
            return first;
        }
        return second == null ? "" : second;
    }

    private static String nullToEmpty(String value) {
        return value == null ? "" : value;
    }

    /** Resolves relative/protocol-relative cover URLs returned by some extensions. */
    private static String absoluteAssetUrl(Source source, String url) {
        if (url == null) {
            return "";
        }
        String value = url.trim();
        if (value.isEmpty()) {
            return "";
        }
        if (value.startsWith("//")) {
            return "https:" + value;
        }
        if (value.startsWith("http://") || value.startsWith("https://") || value.startsWith("data:")) {
            return value;
        }
        if (source instanceof HttpSource) {
            String base = nullToEmpty(((HttpSource) source).getBaseUrl()).trim();
            while (base.endsWith("/")) {
                base = base.substring(0, base.length() - 1);
            }
            if (!base.isEmpty()) {
                if (value.startsWith("/")) {
                    return base + value;
                }
                try {
                    return new URL(new URL(base + "/"), value).toString();
                } catch (Throwable ignored) {
                    return base + "/" + value;
                }
            }
        }
        return value;
    }

    private static Throwable rootCause(Throwable error) {
        Throwable cause = error;
        int guard = 0;
        while (cause.getCause() != null && cause.getCause() != cause && guard++ < 32) {
            if (cause instanceof InvocationTargetException) {
                cause = cause.getCause();
                continue;
            }
            cause = cause.getCause();
        }
        return cause;
    }

    private static String json(String value) {
        if (value == null) {
            return "null";
        }
        StringBuilder out = new StringBuilder("\"");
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
                        out.append(String.format("\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
            }
        }
        out.append('"');
        return out.toString();
    }
}

