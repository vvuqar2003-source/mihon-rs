package eu.kanade.tachiyomi.network;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;
import okhttp3.Cookie;
import okhttp3.CookieJar;
import okhttp3.HttpUrl;
import okhttp3.OkHttpClient;

public class NetworkHelper {
    public static final NetworkHelper INSTANCE = new NetworkHelper();

    private final OkHttpClient client;

    protected NetworkHelper() {
        CookieJar cookieJar = new CookieJar() {
            private final Map<String, List<Cookie>> cookies = new ConcurrentHashMap<>();

            @Override
            public void saveFromResponse(HttpUrl url, List<Cookie> newCookies) {
                cookies.computeIfAbsent(url.host(), key -> Collections.synchronizedList(new ArrayList<>())).addAll(newCookies);
            }

            @Override
            public List<Cookie> loadForRequest(HttpUrl url) {
                List<Cookie> list = cookies.get(url.host());
                if (list == null) {
                    return Collections.emptyList();
                }
                synchronized (list) {
                    return new ArrayList<>(list);
                }
            }
        };
        OkHttpClient.Builder builder = new OkHttpClient.Builder()
                .connectTimeout(30, TimeUnit.SECONDS)
                .readTimeout(90, TimeUnit.SECONDS)
                .writeTimeout(90, TimeUnit.SECONDS)
                .callTimeout(120, TimeUnit.SECONDS)
                .followRedirects(true)
                .followSslRedirects(true)
                .cookieJar(cookieJar)
                // TachiyomiX's KeiSource checks for these interceptors by simple class name.
                .addInterceptor(new eu.kanade.tachiyomi.network.interceptor.UserAgentInterceptor())
                .addInterceptor(new eu.kanade.tachiyomi.network.interceptor.UncaughtExceptionInterceptor())
                .addInterceptor(new eu.kanade.tachiyomi.network.interceptor.CloudflareInterceptor())
                // Some extensions (old TachiyomiX style, e.g. Gölge Bahçesi) answer the page-list
                // request with a Cloudflare Turnstile challenge and expect the app to open a WebView
                // captcha. The bridge has no WebView, so fail fast with a readable message instead of
                // letting the extension's Android UI code die with a confusing ClassNotFound/NoSuchMethod.
                .addInterceptor(chain -> {
                    okhttp3.Response response = chain.proceed(chain.request());
                    if (!response.isSuccessful()) {
                        String body = "";
                        try {
                            body = response.peekBody(8192).string();
                        } catch (Throwable ignored) {
                            // no readable body
                        }
                        String challenge = turnstileChallengeMessage(body);
                        if (challenge != null) {
                            response.close();
                            throw new java.io.IOException(challenge);
                        }
                    }
                    return response;
                });
        if (System.getenv("MIKEYOMI_BRIDGE_DEBUG") != null) {
            // Diagnostics: MIKEYOMI_BRIDGE_DEBUG=1 + MIKEYOMI_BRIDGE_LOG=1 prints every bridge HTTP call.
            builder.addInterceptor(chain -> {
                okhttp3.Request request = chain.request();
                long started = System.nanoTime();
                String requestBody = "";
                try {
                    okhttp3.RequestBody body = request.body();
                    if (body != null && !body.isDuplex() && !body.isOneShot()) {
                        okio.Buffer buffer = new okio.Buffer();
                        body.writeTo(buffer);
                        requestBody = buffer.readUtf8();
                    }
                } catch (Throwable ignored) {
                    // body not replayable; ignore for logging
                }
                try {
                    okhttp3.Response response = chain.proceed(request);
                    String responseBody = "";
                    try {
                        responseBody = response.peekBody(2048).string();
                    } catch (Throwable ignored) {
                        // ignore for logging
                    }
                    System.err.println("[bridge] HTTP " + response.code() + " " + request.method() + " "
                            + request.url() + " (" + (System.nanoTime() - started) / 1_000_000 + " ms)"
                            + " reqHeaders=" + request.headers() + " reqBody=" + requestBody
                            + " respBody=" + responseBody);
                    return response;
                } catch (Throwable error) {
                    System.err.println("[bridge] HTTP FAIL " + request.method() + " " + request.url()
                            + " -> " + error);
                    throw error;
                }
            });
        }
        client = builder.build();
    }

    public OkHttpClient getClient() {
        return client;
    }

    /** Returns a readable error message when the body is a Cloudflare Turnstile challenge JSON. */
    private static String turnstileChallengeMessage(String body) {
        if (body == null || !body.contains("\"challenge\":true") || !body.contains("turnstile")) {
            return null;
        }
        String sitekey = "";
        int key = body.indexOf("\"sitekey\":\"");
        if (key >= 0) {
            int start = key + "\"sitekey\":\"".length();
            int end = body.indexOf('"', start);
            if (end > start) {
                sitekey = body.substring(start, end);
            }
        }
        return "Cloudflare Turnstile dogrulamasi gerekiyor"
                + (sitekey.isEmpty() ? "" : " (sitekey: " + sitekey + ")")
                + ". Bu eklenti sayfalari WebView captcha ile aciyor; PC koprusunde WebView desteklenmiyor"
                + " (arama ve bolum listesi calismaya devam eder).";
    }
}
