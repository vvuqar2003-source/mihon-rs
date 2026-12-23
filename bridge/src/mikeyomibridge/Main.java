package mikeyomibridge;

import eu.kanade.tachiyomi.source.model.FilterList;
import eu.kanade.tachiyomi.source.model.MangasPage;
import eu.kanade.tachiyomi.source.model.Page;
import eu.kanade.tachiyomi.source.model.SChapter;
import eu.kanade.tachiyomi.source.model.SManga;
import eu.kanade.tachiyomi.source.model.SMangaUpdate;
import java.io.BufferedReader;
import java.io.File;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import kotlin.coroutines.Continuation;
import kotlin.coroutines.CoroutineContext;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlin.jvm.functions.Function1;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonElement;
import kotlinx.serialization.json.JsonObject;
import kotlinx.serialization.json.JsonPrimitive;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.Response;

/**
 * Worker process that runs Android/JVM extension jars (plain JVM class files from the extension
 * repository's jarUrl) against the Java shim of Mikeyomi's source-api and prints JSON results.
 *
 * <p>Two modes:
 * <ul>
 *   <li>one-shot: {@code Main <list|search|chapters|pages|fetch-image> <jar> ...} prints one JSON
 *       document and exits;</li>
 *   <li>persistent: {@code Main --server} reads one JSON request per stdin line and writes one JSON
 *       response per stdout line ({@code {"id":N,"ok":true,"result":...}} or
 *       {@code {"id":N,"ok":false,"error":"..."}}). Extension jars and sources are cached across
 *       requests so the JVM is started once instead of once per call.</li>
 * </ul>
 */
public final class Main {
    private static final Object COROUTINE_SUSPENDED =
            kotlin.coroutines.intrinsics.IntrinsicsKt.getCOROUTINE_SUSPENDED();
    private static final int MAX_PAGE_CACHE = 24;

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

    private static final class CachedJar {
        final String canonicalPath;
        final long lastModified;
        final long length;
        final URLClassLoader loader;
        final List<Object> sources;

        CachedJar(String canonicalPath, long lastModified, long length, URLClassLoader loader, List<Object> sources) {
            this.canonicalPath = canonicalPath;
            this.lastModified = lastModified;
            this.length = length;
            this.loader = loader;
            this.sources = sources;
        }
    }

    private Main() {
    }

    public static void main(String[] args) {
        try {
            System.setOut(new PrintStream(
                    new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8));
            System.setErr(new PrintStream(
                    new FileOutputStream(FileDescriptor.err), true, StandardCharsets.UTF_8));
            if (args.length == 1 && (args[0].equals("--server") || args[0].equals("serve"))) {
                runServer();
                // OkHttp leaves non-daemon threads behind; exit explicitly after shutdown/EOF.
                System.exit(0);
                return;
            }
            if (args.length < 2) {
                throw new IllegalArgumentException(
                        "usage: Main <list|search|chapters|pages|fetch-image> <jar> ... | Main --server");
            }
            String command = args[0];
            String jar = args[1];
            switch (command) {
                case "list":
                    System.out.println(listJson(jar));
                    break;
                case "search":
                    System.out.println(searchJson(jar, Integer.parseInt(args[2]), args[3]));
                    break;
                case "chapters":
                    System.out.println(chaptersJson(jar, Integer.parseInt(args[2]), args[3],
                            args.length > 4 ? args[4] : ""));
                    break;
                case "pages":
                    System.out.println(pagesJson(jar, Integer.parseInt(args[2]), args[3],
                            args.length > 4 ? args[4] : ""));
                    break;
                case "fetch-image":
                    if (args.length < 7) {
                        throw new IllegalArgumentException(
                                "usage: Main fetch-image <jar> <index> <chapterUrl> <chapterName> <pageIndex> <outFile>");
                    }
                    System.out.println(fetchImageJson(jar, Integer.parseInt(args[2]), args[3], args[4],
                            Integer.parseInt(args[5]), args[6]));
                    break;
                default:
                    throw new IllegalArgumentException("unknown command: " + command);
            }
            System.out.flush();
            // Extensions use OkHttp, whose idle dispatcher/connection-pool threads are non-daemon and
            // keep the JVM alive for ~60 s after the command finishes. Exit explicitly instead.
            System.exit(0);
        } catch (Throwable error) {
            System.err.println("ERROR: " + rootCause(error));
            if (System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null) {
                error.printStackTrace();
            }
            System.exit(1);
        }
    }

    // ---------------------------------------------------------------- persistent server

    private static void runServer() throws Exception {
        PrintStream protocol = new PrintStream(
                new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
        // Extension code may print to System.out; keep the real stdout clean for protocol lines.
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
                    case "ping":
                        result = "{\"pong\":true}";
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
                    case "chapters":
                        result = chaptersJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "title"));
                        break;
                    case "pages":
                        result = pagesJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "name"));
                        break;
                    case "fetch-image":
                        result = fetchImageJson(field(request, "jar"), intField(request, "index"),
                                field(request, "url"), field(request, "name"), intField(request, "page"),
                                field(request, "outFile"));
                        break;
                    default:
                        throw new IllegalArgumentException("unknown command: " + command);
                }
                protocol.println("{\"id\":" + idRaw + ",\"ok\":true,\"result\":" + result + "}");
            } catch (Throwable error) {
                if (System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null) {
                    error.printStackTrace();
                }
                protocol.println("{\"id\":" + idRaw + ",\"ok\":false,\"error\":"
                        + json(rootCause(error).toString()) + "}");
            }
            protocol.flush();
        }
        // stdin closed: the parent process is gone. Exit explicitly (OkHttp keeps non-daemon threads).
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
        List<Object> sources = jarAt(jarPath).sources;
        StringBuilder out = new StringBuilder("[");
        for (int i = 0; i < sources.size(); i++) {
            Object source = sources.get(i);
            if (i > 0) {
                out.append(',');
            }
            out.append("{\"index\":").append(i)
                    .append(",\"name\":").append(json(stringProp(source, "getName")))
                    .append(",\"lang\":").append(json(stringProp(source, "getLang")))
                    .append(",\"baseUrl\":").append(json(stringProp(source, "getBaseUrl")))
                    .append(",\"id\":").append(longProp(source, "getId"))
                    .append('}');
        }
        out.append(']');
        return out.toString();
    }

    private static String searchJson(String jarPath, int index, String query) throws Throwable {
        Object source = sourceAt(jarPath, index);
        FilterList filters = filtersOf(source);
        Object result = runSuspend(cont -> invoke(source, "getSearchManga",
                new Class[] {int.class, String.class, FilterList.class, Continuation.class},
                1, query, filters, cont));
        List<SManga> mangas = result instanceof MangasPage ? ((MangasPage) result).getMangas() : Collections.emptyList();
        StringBuilder out = new StringBuilder("[");
        int count = 0;
        for (SManga manga : mangas) {
            if (manga == null) {
                continue;
            }
            if (count++ > 0) {
                out.append(',');
            }
            out.append("{\"title\":").append(json(manga.getTitle()))
                    .append(",\"url\":").append(json(manga.getUrl()))
                    .append(",\"author\":").append(json(firstNonEmpty(manga.getAuthor(), manga.getArtist())))
                    .append(",\"thumbnail\":").append(json(nullToEmpty(manga.getThumbnail_url())))
                    .append('}');
        }
        out.append(']');
        return out.toString();
    }

    private static String chaptersJson(String jarPath, int index, String mangaUrl, String title) throws Throwable {
        Object source = sourceAt(jarPath, index);
        SManga manga = SManga.Companion.create();
        manga.setUrl(mangaUrl);
        manga.setTitle(title == null ? "" : title);
        Object updateResult = runSuspend(cont -> invoke(source, "getMangaUpdate",
                new Class[] {SManga.class, List.class, boolean.class, boolean.class, Continuation.class},
                manga, new ArrayList<SChapter>(), Boolean.TRUE, Boolean.TRUE, cont));
        SManga updated = manga;
        List<?> chapters = null;
        if (updateResult instanceof SMangaUpdate) {
            SMangaUpdate update = (SMangaUpdate) updateResult;
            if (update.legacyManga != null) {
                updated = update.legacyManga;
            }
            if (update.legacyChapters != null) {
                chapters = update.legacyChapters;
            }
            if (chapters == null && update.chapters != null) {
                Object value = invokeSuspendFunction(update.chapters);
                if (value instanceof List) {
                    chapters = (List<?>) value;
                }
            }
            if (update.manga != null && update.legacyManga == null) {
                try {
                    Object value = invokeSuspendFunction(update.manga);
                    if (value instanceof SManga) {
                        updated = (SManga) value;
                    }
                } catch (Throwable ignored) {
                    // keep the original manga when the details lambda fails
                }
            }
        }
        if (chapters == null) {
            chapters = Collections.emptyList();
        }

        StringBuilder out = new StringBuilder("{\"manga\":{");
        out.append("\"title\":").append(json(updated.getTitle()))
                .append(",\"author\":").append(json(firstNonEmpty(updated.getAuthor(), updated.getArtist())))
                .append(",\"artist\":").append(json(nullToEmpty(updated.getArtist())))
                .append(",\"description\":").append(json(nullToEmpty(updated.getDescription())))
                .append(",\"thumbnail\":").append(json(nullToEmpty(updated.getThumbnail_url())))
                .append(",\"status\":").append(updated.getStatus())
                .append("},\"chapters\":[");
        int count = 0;
        for (Object item : chapters) {
            if (!(item instanceof SChapter)) {
                continue;
            }
            SChapter chapter = (SChapter) item;
            if (count == 0 && System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null) {
                System.err.println("[bridge] chapter class: " + chapter.getClass().getName());
                for (Method m : chapter.getClass().getMethods()) {
                    if (m.getParameterCount() == 0 && m.getName().startsWith("get")) {
                        try {
                            System.err.println("  " + m.getName() + " = " + m.invoke(chapter));
                        } catch (Throwable ignored) {
                            // skip
                        }
                    }
                }
            }
            if (count++ > 0) {
                out.append(',');
            }
            out.append("{\"name\":").append(json(chapter.getName()))
                    .append(",\"url\":").append(json(chapter.getUrl()))
                    .append(",\"number\":").append(json(chapterNumber(chapter)))
                    .append(",\"volume\":").append(json(chapterVolume(chapter)))
                    .append('}');
        }
        out.append("]}");
        return out.toString();
    }

    private static String pagesJson(String jarPath, int index, String chapterUrl, String chapterName) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        List<Page> pages = pagesOf(cached, index, chapterUrl, chapterName);
        if (System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null && !pages.isEmpty()) {
            System.err.println("[bridge] first page.url=" + pages.get(0).getUrl()
                    + " imageUrl=" + pages.get(0).getImageUrl());
        }
        Object source = sourceIn(cached, index);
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
                    imageUrl = imageRequestOf(source, page).url().toString();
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

    /**
     * Downloads the image of one page through the source's own OkHttp request
     * (`imageRequest(page)`), so mirrors, Referer/User-Agent headers and cookies set by the
     * extension are honoured. Writes the bytes to outFile and returns a JSON summary.
     */
    private static String fetchImageJson(String jarPath, int index, String chapterUrl, String chapterName,
            int pageIndex, String outFile) throws Throwable {
        CachedJar cached = jarAt(jarPath);
        List<Page> pages = pagesOf(cached, index, chapterUrl, chapterName);
        if (pageIndex < 0 || pageIndex >= pages.size()) {
            throw new IllegalArgumentException("page index out of range: " + pageIndex
                    + " (chapter has " + pages.size() + " pages)");
        }
        Object source = sourceIn(cached, index);
        Page page = pages.get(pageIndex);
        Request request = imageRequestOf(source, page);
        OkHttpClient client = clientOf(source);
        try (Response response = client.newCall(request).execute()) {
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
        File file = new File(jarPath);
        if (!file.isFile()) {
            throw new IllegalArgumentException("extension jar not found: " + jarPath);
        }
        String key = file.getCanonicalPath();
        long modified = file.lastModified();
        long length = file.length();
        CachedJar cached = JAR_CACHE.get(key);
        if (cached != null && cached.lastModified == modified && cached.length == length) {
            Thread.currentThread().setContextClassLoader(cached.loader);
            return cached;
        }
        if (cached != null) {
            try {
                cached.loader.close();
            } catch (Throwable ignored) {
                // best effort; the jar may be replaced below on Windows only after the handle closes
            }
            JAR_CACHE.remove(key);
            PAGE_CACHE.clear();
        }
        URLClassLoader loader = new URLClassLoader(
                new URL[] {file.toURI().toURL()}, Main.class.getClassLoader());
        Thread.currentThread().setContextClassLoader(loader);
        Class<?> generated = Class.forName("keiyoushi.source.Generated", true, loader);
        Object factory = generated.getDeclaredConstructor().newInstance();
        List<Object> sources = new ArrayList<>();
        if (findMethod(generated, "createSources", new Class[0]) != null) {
            Object result = invoke(factory, "createSources", new Class[0]);
            if (!(result instanceof List)) {
                throw new IllegalStateException("Generated.createSources() did not return a List");
            }
            for (Object item : (List<?>) result) {
                if (item != null) {
                    sources.add(item);
                }
            }
        } else {
            // Older extension jars: keiyoushi.source.Generated is the single source itself
            // and does not implement SourceFactory.createSources().
            sources.add(factory);
        }
        cached = new CachedJar(key, modified, length, loader, sources);
        JAR_CACHE.put(key, cached);
        return cached;
    }

    private static Object sourceIn(CachedJar cached, int index) {
        if (index < 0 || index >= cached.sources.size()) {
            throw new IllegalArgumentException("source index out of range: " + index);
        }
        Thread.currentThread().setContextClassLoader(cached.loader);
        return cached.sources.get(index);
    }

    private static Object sourceAt(String jarPath, int index) throws Throwable {
        return sourceIn(jarAt(jarPath), index);
    }

    private static FilterList filtersOf(Object source) {
        try {
            Object value = invoke(source, "getFilterList", new Class[0]);
            if (value instanceof FilterList) {
                return (FilterList) value;
            }
        } catch (Throwable ignored) {
            // source has no filters
        }
        return new FilterList(new eu.kanade.tachiyomi.source.model.Filter[0]);
    }

    /**
     * Page list of a chapter, keeping only pages that have a resolvable image URL. Cached per
     * (jar, source, chapter) so repeated page loads and fetch-image reuse the same Page objects.
     */
    private static List<Page> pagesOf(CachedJar cached, int index, String chapterUrl, String chapterName)
            throws Throwable {
        Object source = sourceIn(cached, index);
        String name = chapterName == null ? "" : chapterName;
        String url = chapterUrl == null ? "" : chapterUrl;
        String key = cached.canonicalPath + "#" + index + "#" + name + "#" + url;
        List<Page> hit = PAGE_CACHE.get(key);
        if (hit != null) {
            return hit;
        }
        SChapter chapter = SChapter.Companion.create();
        chapter.setUrl(url);
        chapter.setName(name);
        Object result = runSuspend(cont -> invoke(source, "getPageList",
                new Class[] {SChapter.class, Continuation.class}, chapter, cont));
        List<?> raw = result instanceof List ? (List<?>) result : Collections.emptyList();
        List<Page> pages = new ArrayList<>();
        for (Object item : raw) {
            if (!(item instanceof Page)) {
                continue;
            }
            Page page = (Page) item;
            String imageUrl = page.getImageUrl();
            if (imageUrl == null || imageUrl.isEmpty()) {
                Object resolved = runSuspend(cont -> invoke(source, "getImageUrl",
                        new Class[] {Page.class, Continuation.class}, page, cont));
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
        try {
            Object value = invoke(source, "imageRequest", new Class[] {Page.class}, page);
            if (value instanceof Request) {
                return (Request) value;
            }
        } catch (NoSuchMethodException ignored) {
            // Fall through to the plain imageUrl request below.
        }
        String imageUrl = page.getImageUrl();
        if (imageUrl == null || imageUrl.isEmpty()) {
            throw new IllegalStateException("page has no image URL and source has no imageRequest(Page)");
        }
        if (imageUrl.startsWith("/")) {
            imageUrl = stringProp(source, "getBaseUrl") + imageUrl;
        }
        Request.Builder builder = new Request.Builder().url(imageUrl);
        try {
            Object headers = invoke(source, "getHeaders", new Class[0]);
            if (headers instanceof okhttp3.Headers) {
                builder.headers((okhttp3.Headers) headers);
            }
        } catch (Throwable ignored) {
            // no headers available
        }
        return builder.build();
    }

    private static OkHttpClient clientOf(Object source) {
        try {
            Object value = invoke(source, "getClient", new Class[0]);
            if (value instanceof OkHttpClient) {
                return (OkHttpClient) value;
            }
        } catch (Throwable ignored) {
            // fall through to the shared client
        }
        return eu.kanade.tachiyomi.network.NetworkHelper.INSTANCE.getClient();
    }

    // ---------------------------------------------------------------- reflection helpers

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
            if (method.getName().equals(name) && Arrays.equals(method.getParameterTypes(), parameterTypes)) {
                method.setAccessible(true);
                return method;
            }
        }
        return null;
    }

    private static Object invoke(Object target, String name, Class<?>[] parameterTypes, Object... args) throws Throwable {
        Method method = findMethod(target.getClass(), name, parameterTypes);
        if (method == null) {
            throw new NoSuchMethodException(target.getClass().getName() + "." + name + Arrays.toString(parameterTypes));
        }
        try {
            return method.invoke(target, args);
        } catch (InvocationTargetException error) {
            throw error.getCause() == null ? error : error.getCause();
        }
    }

    private static String stringProp(Object target, String name) {
        try {
            Object value = invoke(target, name, new Class[0]);
            return value == null ? "" : String.valueOf(value);
        } catch (Throwable ignored) {
            return "";
        }
    }

    private static long longProp(Object target, String name) {
        try {
            Object value = invoke(target, name, new Class[0]);
            if (value instanceof Number) {
                return ((Number) value).longValue();
            }
        } catch (Throwable ignored) {
            // fall through
        }
        return 0L;
    }

    private interface SuspendCall {
        Object call(Continuation<Object> continuation) throws Throwable;
    }

    private static Object runSuspend(SuspendCall call) throws Throwable {
        BlockingContinuation continuation = new BlockingContinuation();
        Object result = call.call(continuation);
        if (result == COROUTINE_SUSPENDED) {
            continuation.latch.await();
            if (continuation.error != null) {
                throw continuation.error;
            }
            return continuation.result;
        }
        return result;
    }

    private static Object invokeSuspendFunction(Function1 function) throws Throwable {
        return runSuspend(cont -> function.invoke(cont));
    }

    private static final class BlockingContinuation implements Continuation<Object> {
        final CountDownLatch latch = new CountDownLatch(1);
        volatile Object result;
        volatile Throwable error;

        @Override
        public CoroutineContext getContext() {
            return EmptyCoroutineContext.INSTANCE;
        }

        @Override
        public void resumeWith(Object value) {
            try {
                if (value != null && value.getClass().getName().equals("kotlin.Result$Failure")) {
                    Field field = value.getClass().getDeclaredField("exception");
                    field.setAccessible(true);
                    Object exception = field.get(value);
                    error = exception instanceof Throwable ? (Throwable) exception : new RuntimeException(String.valueOf(exception));
                } else {
                    result = value;
                }
            } catch (Throwable reflectionError) {
                error = reflectionError;
            } finally {
                latch.countDown();
            }
        }
    }

    // ---------------------------------------------------------------- model helpers

    private static String chapterNumber(SChapter chapter) {
        try {
            Object number = invoke(chapter, "getNumber", new Class[0]);
            if (number instanceof String && !((String) number).isEmpty() && !"nan".equals(number)) {
                return (String) number;
            }
        } catch (Throwable ignored) {
            // fall through to legacy chapter_number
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
            String volume = chapter.getVolume();
            if (volume != null && !volume.isEmpty() && !"nan".equals(volume)) {
                return volume;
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

    /** Deepest cause of an error, used for readable bridge error messages. */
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
