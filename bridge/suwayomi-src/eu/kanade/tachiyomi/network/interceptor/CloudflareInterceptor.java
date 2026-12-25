package eu.kanade.tachiyomi.network.interceptor;

import eu.kanade.tachiyomi.network.NetworkHelper;
import java.io.IOException;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;
import mikeyomibridge.CloudflareChallengeSolver;
import okhttp3.Cookie;
import okhttp3.HttpUrl;
import okhttp3.Interceptor;
import okhttp3.Request;
import okhttp3.Response;

/**
 * Shadows Suwayomi's FlareSolverr-based CloudflareInterceptor (this classes dir is placed before
 * the Suwayomi jar on the worker classpath).
 *
 * <p>Standard extensions (e.g. Webtoon Hatti) rely on the default NetworkHelper client whose
 * CloudflareInterceptor solves Cloudflare's "managed challenge" (HTTP 403 with
 * {@code cf-mitigated: challenge}) by opening the page in a WebView. Here a real installed
 * Chromium-based browser is launched hidden off-screen with a throw-away profile, waits for the
 * challenge to clear, then stores the resulting cookies (cf_clearance / __cf_bm) and browser
 * User-Agent into NetworkHelper's cookie store and retries the request once. Challenge-free
 * responses pass straight through.
 */
public class CloudflareInterceptor implements Interceptor {
    private static final ThreadLocal<Boolean> RETRYING = new ThreadLocal<>();
    private final Function1<String, Unit> setUserAgent;

    public CloudflareInterceptor(Function1<String, Unit> setUserAgent) {
        this.setUserAgent = setUserAgent;
    }

    @Override
    public Response intercept(Chain chain) throws IOException {
        Request request = chain.request();
        Response response = chain.proceed(request);
        if (Boolean.TRUE.equals(RETRYING.get()) || !isChallenge(response)
                || mikeyomibridge.WebViewSession.forUrl(request.url()) != null) {
            return response;
        }
        String url = request.url().toString();
        System.err.println("[cloudflare] challenge detected on " + url + " (HTTP "
                + response.code() + (isBrowserVerification(response) ? ", browser verification" : "")
                + "), solving in hidden browser...");
        CloudflareChallengeSolver.Solution solution = CloudflareChallengeSolver.solve(url);
        if (solution == null) {
            System.err.println("[cloudflare] solver returned no cookies; passing original response");
            return response;
        }
        storeCookies(request.url(), solution);
        if (solution.userAgent != null && !solution.userAgent.isEmpty()) {
            try {
                if (setUserAgent != null) {
                    setUserAgent.invoke(solution.userAgent);
                }
            } catch (Throwable error) {
                System.err.println("[cloudflare] could not update user agent: " + error);
            }
        }
        response.close();
        Request.Builder retry = request.newBuilder();
        if (solution.userAgent != null && !solution.userAgent.isEmpty()) {
            retry.header("User-Agent", solution.userAgent);
        }
        RETRYING.set(Boolean.TRUE);
        try {
            Response retried = chain.proceed(retry.build());
            System.err.println("[cloudflare] retried " + url + " -> HTTP " + retried.code());
            return retried;
        } finally {
            RETRYING.remove();
        }
    }

    /** True for MangaDex's POWBlock "Browser verification..." page (HTTP 200 HTML). */
    private static boolean isBrowserVerification(Response response) {
        try {
            String contentType = response.header("Content-Type");
            if (contentType == null || !contentType.toLowerCase(Locale.ROOT).contains("text/html")) {
                return false;
            }
            String body = response.peekBody(65536).string();
            return body.contains("MangaDex - Browser verification")
                    || body.contains("POWBlock")
                    || body.contains("id=\"results-inprogress\"")
                    || body.contains("id=c style=display:none")
                    || body.contains("challenge-assets/challenge.js");
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static boolean isChallenge(Response response) {
        if (isBrowserVerification(response)) {
            return true;
        }
        if (response.isSuccessful()) {
            return false;
        }
        int code = response.code();
        if (code != 403 && code != 503 && code != 429) {
            return false;
        }
        String mitigated = response.header("cf-mitigated");
        if (mitigated != null && mitigated.toLowerCase(Locale.ROOT).contains("challenge")) {
            return true;
        }
        String server = response.header("Server");
        if (server == null || !server.toLowerCase(Locale.ROOT).contains("cloudflare")) {
            return false;
        }
        try {
            String body = response.peekBody(32768).string();
            return body.contains("Just a moment")
                    || body.contains("_cf_chl_opt")
                    || body.contains("challenges.cloudflare.com")
                    || body.contains("cf-browser-verification")
                    || body.contains("cf_chl_");
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static void storeCookies(HttpUrl url, CloudflareChallengeSolver.Solution solution) {
        try {
            List<Cookie> cookies = new ArrayList<>();
            for (CloudflareChallengeSolver.CookieData data : solution.cookies) {
                try {
                    Cookie.Builder builder = new Cookie.Builder()
                            .name(data.name)
                            .value(data.value)
                            .path(data.path == null || data.path.isEmpty() ? "/" : data.path);
                    String domain = data.domain;
                    if (domain.startsWith(".")) {
                        builder.domain(domain.substring(1));
                    } else {
                        builder.hostOnlyDomain(domain);
                    }
                    if (data.expires > 0) {
                        builder.expiresAt(data.expires * 1000L);
                    }
                    if (data.httpOnly) {
                        builder.httpOnly();
                    }
                    if (data.secure) {
                        builder.secure();
                    }
                    cookies.add(builder.build());
                } catch (Throwable error) {
                    System.err.println("[cloudflare] skip cookie " + data.name + ": " + error);
                }
            }
            if (cookies.isEmpty()) {
                return;
            }
            NetworkHelper helper = org.koin.java.KoinJavaComponent.get(NetworkHelper.class);
            helper.getCookieStore().addAll(url, cookies);
            System.err.println("[cloudflare] stored " + cookies.size() + " cookies for "
                    + url.host());
        } catch (Throwable error) {
            System.err.println("[cloudflare] storing cookies failed: " + error);
        }
    }
}
