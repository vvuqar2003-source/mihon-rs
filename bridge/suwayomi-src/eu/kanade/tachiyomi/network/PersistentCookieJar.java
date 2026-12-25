package eu.kanade.tachiyomi.network;

import java.util.ArrayList;
import java.util.List;
import mikeyomibridge.WebViewSession;
import okhttp3.Cookie;
import okhttp3.CookieJar;
import okhttp3.HttpUrl;

/** Suwayomi's NetworkHelper constructs this class with its existing Android cookie store. */
public final class PersistentCookieJar implements CookieJar {
    private final PersistentCookieStore store;

    public PersistentCookieJar(PersistentCookieStore store) {
        this.store = store;
    }

    @Override
    public void saveFromResponse(HttpUrl url, List<Cookie> cookies) {
        store.addAll(url, cookies);
    }

    @Override
    public List<Cookie> loadForRequest(HttpUrl url) {
        WebViewSession session = WebViewSession.forUrl(url);
        if (session == null) return store.get(url);
        List<Cookie> result = new ArrayList<>(session.matching(url));
        for (Cookie cookie : store.get(url)) {
            if (cookie.matches(url) && result.stream().noneMatch(saved -> saved.name().equals(cookie.name()))) {
                result.add(cookie);
            }
        }
        return result;
    }
}
