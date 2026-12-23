package mikeyomibridge;

import android.graphics.Bitmap;
import android.graphics.Picture;
import android.net.Uri;
import android.net.http.SslCertificate;
import android.os.Bundle;
import android.os.Message;
import android.print.PrintDocumentAdapter;
import android.view.View;
import android.webkit.DownloadListener;
import android.webkit.ValueCallback;
import android.webkit.WebBackForwardList;
import android.webkit.WebChromeClient;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.webkit.WebViewProvider;
import android.webkit.WebViewRenderProcess;
import android.webkit.WebViewRenderProcessClient;
import xyz.nulldev.androidcompat.webkit.KcefWebSettings;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Lightweight in-process replacement for Suwayomi's offscreen CEF WebViewProvider.
 *
 * <p>mikeyomi only uses extension WebViews for Cloudflare Turnstile captcha dialogs: TachiyomiX's
 * captcha helper builds a small HTML page, registers a {@code turnstileBridge} JavaScript
 * interface, loads the page and waits for that interface to receive {@code token:...}/{@code
 * error:...}. Spawning Chromium Embedded Framework for that costs 80-130 MB of helper processes
 * and an additional CEF browser inside the JVM, while the challenge itself is already solved by
 * {@link RealBrowserCaptcha} in a hidden stock Chromium browser. This provider keeps the page HTML,
 * remembers registered JavaScript interfaces and lets {@link CaptchaOverlay} deliver the solver
 * result straight to the bridge object, so no CEF binary, helper process or browser is ever started.
 */
public final class LightWebViewProvider implements InvocationHandler {
    private final WebSettings settings = new KcefWebSettings();
    final Map<String, String> urlHttpMapping = new LinkedHashMap<>();
    private final Map<String, Object> jsInterfaces = new LinkedHashMap<>();
    private WebViewClient webViewClient = new WebViewClient();
    private WebChromeClient webChromeClient = new WebChromeClient();
    private String lastUrl = "about:blank";

    public static WebViewProvider create(WebView view) {
        LightWebViewProvider impl = new LightWebViewProvider();
        WebViewProvider proxy = (WebViewProvider) Proxy.newProxyInstance(
                WebViewProvider.class.getClassLoader(),
                new Class<?>[] {WebViewProvider.class},
                impl);
        CaptchaOverlay.setProvider(impl);
        return proxy;
    }

    @Override
    public Object invoke(Object proxy, Method method, Object[] args) {
        String name = method.getName();
        if (method.getDeclaringClass() == Object.class) {
            switch (name) {
                case "toString":
                    return "LightWebViewProvider";
                case "hashCode":
                    return System.identityHashCode(proxy);
                case "equals":
                    return proxy == (args == null ? null : args[0]);
                default:
                    return null;
            }
        }
        try {
            switch (name) {
                case "init":
                    if (args != null && args.length > 0 && args[0] instanceof Map) {
                        for (Map.Entry<?, ?> entry : ((Map<?, ?>) args[0]).entrySet()) {
                            if (entry.getKey() != null && entry.getValue() != null) {
                                jsInterfaces.put(String.valueOf(entry.getKey()), entry.getValue());
                            }
                        }
                    }
                    return null;
                case "getSettings":
                    return settings;
                case "addJavascriptInterface":
                    if (args != null && args.length >= 2 && args[1] != null) {
                        jsInterfaces.put(String.valueOf(args[1]), args[0]);
                    }
                    return null;
                case "removeJavascriptInterface":
                    if (args != null && args.length >= 1 && args[0] != null) {
                        jsInterfaces.remove(String.valueOf(args[0]));
                    }
                    return null;
                case "loadDataWithBaseURL":
                    loadPage(
                            args != null && args.length > 0 && args[0] != null
                                    ? String.valueOf(args[0])
                                    : "about:blank",
                            args != null && args.length > 1 && args[1] != null
                                    ? String.valueOf(args[1])
                                    : "");
                    return null;
                case "loadData":
                    loadPage(
                            "about:blank",
                            args != null && args.length > 0 && args[0] != null
                                    ? String.valueOf(args[0])
                                    : "");
                    return null;
                case "loadUrl":
                    if (args != null && args.length > 0 && args[0] != null
                            && !String.valueOf(args[0]).isEmpty()) {
                        lastUrl = String.valueOf(args[0]);
                    }
                    return null;
                case "getUrl":
                case "getOriginalUrl":
                    return lastUrl;
                case "getTitle":
                    return "";
                case "getWebViewClient":
                    return webViewClient;
                case "setWebViewClient":
                    if (args != null && args.length > 0 && args[0] instanceof WebViewClient) {
                        webViewClient = (WebViewClient) args[0];
                    }
                    return null;
                case "getWebChromeClient":
                    return webChromeClient;
                case "setWebChromeClient":
                    if (args != null && args.length > 0 && args[0] instanceof WebChromeClient) {
                        webChromeClient = (WebChromeClient) args[0];
                    }
                    return null;
                case "getScale":
                    return 1.0f;
                case "getProgress":
                    return 100;
                case "getContentWidth":
                case "getContentHeight":
                    return 0;
                case "isPrivateBrowsingEnabled":
                    return false;
                case "evaluateJavaScript":
                    if (args != null && args.length > 1 && args[1] instanceof ValueCallback) {
                        try {
                            ((ValueCallback<?>) args[1]).onReceiveValue(null);
                        } catch (Throwable ignored) {
                            // ignore callback errors
                        }
                    }
                    return null;
                case "destroy":
                case "stopLoading":
                case "reload":
                case "clearView":
                case "clearHistory":
                case "clearCache":
                case "clearFormData":
                case "freeMemory":
                case "pauseTimers":
                case "resumeTimers":
                case "onPause":
                case "onResume":
                case "setNetworkAvailable":
                    return null;
                default:
                    break;
            }
        } catch (Throwable error) {
            System.err.println("[lightwebview] " + name + " failed: " + error);
            return null;
        }
        Class<?> returnType = method.getReturnType();
        if (returnType == boolean.class) {
            return false;
        }
        if (returnType == int.class) {
            return 0;
        }
        if (returnType == long.class) {
            return 0L;
        }
        if (returnType == float.class) {
            return 0f;
        }
        if (returnType == double.class) {
            return 0d;
        }
        if (returnType == short.class) {
            return (short) 0;
        }
        if (returnType == byte.class) {
            return (byte) 0;
        }
        if (returnType == char.class) {
            return '\0';
        }
        return null;
    }

    private void loadPage(String baseUrl, String html) {
        String base = baseUrl;
        if (base == null || base.isEmpty() || "null".equals(base)) {
            base = "about:blank";
        }
        while (base.endsWith("/")) {
            base = base.substring(0, base.length() - 1);
        }
        lastUrl = base;
        urlHttpMapping.clear();
        urlHttpMapping.put(base, html == null ? "" : html);
        if (html != null && html.contains("turnstile") && html.contains("sitekey")) {
            CaptchaOverlay.setProvider(this);
            if (CaptchaOverlay.enabled()) {
                CaptchaOverlay.show();
            } else {
                deliverBridgeMessage("error:200500");
            }
        }
    }

    /** Calls {@code postMessage(message)} on the registered JavaScript bridge object. */
    public String deliverBridgeMessage(String message) {
        Object bridge = jsInterfaces.get("turnstileBridge");
        if (bridge == null) {
            for (Map.Entry<String, Object> entry : jsInterfaces.entrySet()) {
                if (entry.getKey() != null
                        && entry.getKey().toLowerCase().contains("turnstile")) {
                    bridge = entry.getValue();
                    break;
                }
            }
        }
        if (bridge == null) {
            return "missing";
        }
        try {
            Method post = bridge.getClass().getMethod("postMessage", String.class);
            post.setAccessible(true);
            post.invoke(bridge, message);
            return "ok";
        } catch (Throwable error) {
            Throwable cause = error.getCause() != null ? error.getCause() : error;
            return "exception:" + cause;
        }
    }
}
