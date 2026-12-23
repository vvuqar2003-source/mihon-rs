package eu.kanade.tachiyomi.source.online;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import okhttp3.Headers;

/**
 * Minimal JVM stand-in for Mikeyomi's abstract HttpSource. TachiyomiX (bundled in each extension
 * jar) extends this class; only the members it actually calls are implemented here.
 */
public abstract class HttpSource {
    public static final String DEFAULT_USER_AGENT =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

    // TachiyomiX replaces this Kotlin lazy delegate reflectively to make headers eager.
    @SuppressWarnings("FieldMayBeFinal")
    private kotlin.Lazy<Headers> headers$delegate = kotlin.LazyKt.lazy(() -> headersBuilder().build());
    private volatile long cachedId = -1L;

    public HttpSource() {
    }

    /** Stand-in for Mikeyomi's injected `network` property (Injekt lazy delegate). */
    public eu.kanade.tachiyomi.network.NetworkHelper getNetwork() {
        return eu.kanade.tachiyomi.network.NetworkHelper.INSTANCE;
    }

    /** Default `client` property: sources may override it with a customized OkHttpClient. */
    public okhttp3.OkHttpClient getClient() {
        return getNetwork().getClient();
    }

    /**
     * Default image request: GET the resolved absolute image URL. Sources that store a relative
     * imageUrl or need a mirror (e.g. MangaDex@Home) override this method.
     */
    protected okhttp3.Request imageRequest(
            eu.kanade.tachiyomi.source.model.Page page) {
        String imageUrl = page.getImageUrl();
        if (imageUrl == null) {
            imageUrl = "";
        }
        if (imageUrl.startsWith("/")) {
            imageUrl = getBaseUrl() + imageUrl;
        }
        return new okhttp3.Request.Builder().url(imageUrl).headers(getHeaders()).build();
    }

    // Abstract Source / HttpSource properties that TachiyomiX calls on `this`.
    public String getName() {
        return "";
    }

    public String getLang() {
        return "";
    }

    public String getBaseUrl() {
        return "";
    }

    public Headers getHeaders() {
        return headers$delegate.getValue();
    }

    public Headers.Builder headersBuilder() {
        return new Headers.Builder().add("User-Agent", DEFAULT_USER_AGENT);
    }

    /** Same id derivation as HttpSource.generateId(name, lang, versionId). */
    public long getId() {
        long id = cachedId;
        if (id == -1L) {
            try {
                String name = (String) getClass().getMethod("getName").invoke(this);
                String lang = (String) getClass().getMethod("getLang").invoke(this);
                id = generateId(name == null ? "" : name, lang == null ? "" : lang, 1) & Long.MAX_VALUE;
            } catch (Exception e) {
                id = getClass().getName().hashCode() & Long.MAX_VALUE;
            }
            cachedId = id;
        }
        return id;
    }

    public static long generateId(String name, String lang, int versionId) {
        try {
            String key = name.toLowerCase() + "/" + lang + "/" + versionId;
            byte[] bytes = MessageDigest.getInstance("MD5").digest(key.getBytes(StandardCharsets.UTF_8));
            long value = 0L;
            for (int i = 0; i < 8; i++) {
                value = (value << 8) | (bytes[i] & 0xffL);
            }
            return value & Long.MAX_VALUE;
        } catch (Exception e) {
            throw new RuntimeException(e);
        }
    }
}
