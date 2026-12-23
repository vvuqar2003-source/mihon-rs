package keiyoushi.c;

import android.webkit.WebView;
import kotlin.jvm.functions.Function0;
import kotlin.jvm.functions.Function1;

/**
 * Replacement for TachiyomiX's WebView captcha overlay controller {@code keiyoushi.c.a} (the
 * extension's class is routed to this one by ExtensionClassLoader when its API matches). The
 * original creates an Android Dialog/Window and reparents the WebView, which relies on Android UI
 * methods that are non-functional stubs in the embedded Suwayomi runtime. This version turns the
 * "show" callback into the captcha overlay stream of the mikeyomi window; "hide" closes it.
 */
public final class a {
    private final WebView webView;
    private final Function0 onCancel;
    private final Function0 onNeedsForeground;
    private final Function1 onError;
    private boolean shown;

    public a(WebView webView, boolean bl, Function0 c, Function0 d, Function0 e, Function1 f) {
        this.webView = webView;
        this.onCancel = c;
        this.onNeedsForeground = d;
        this.onError = f;
        // The lightweight WebView provider starts the solver directly when the captcha HTML is
        // loaded (no JavaScript 'show' event), so register the cancel hook right away.
        if (c != null) {
            mikeyomibridge.CaptchaOverlay.setCancelHook(() -> {
                try {
                    c.invoke();
                } catch (Throwable ignored) {
                    // ignore cancel callback errors
                }
            });
        }
    }

    /** Synthetic default-arguments constructor used by TachiyomiX (mask 48 => e=c, f wrapper). */
    public a(WebView webView, boolean bl, Function0 c, Function0 d, Function0 e, Function1 f, int mask) {
        this(webView, true, c, d, (mask & 16) != 0 ? c : e, (mask & 32) != 0 ? null : f);
    }

    /** Static synthetic accessor called by TachiyomiX when Turnstile asks for interaction. */
    public static void a(a controller, android.graphics.Rect rect, int flags) {
        if (controller == null) {
            return;
        }
        if (!mikeyomibridge.CaptchaOverlay.enabled()) {
            // No mikeyomi window to show the challenge in: report the same way TachiyomiX does when
            // no foreground Activity exists, so headless/CLI runs fail fast instead of timing out.
            if (controller.onNeedsForeground != null) {
                controller.onNeedsForeground.invoke();
            }
            return;
        }
        controller.showOverlay();
    }

    public boolean a() {
        return shown;
    }

    public void b() {
        hideOverlay();
    }

    private synchronized void showOverlay() {
        if (shown) {
            return;
        }
        shown = true;
        mikeyomibridge.CaptchaOverlay.setCancelHook(() -> {
            if (onCancel != null) {
                onCancel.invoke();
            }
        });
        mikeyomibridge.CaptchaOverlay.show();
    }

    private synchronized void hideOverlay() {
        if (!shown) {
            return;
        }
        shown = false;
        mikeyomibridge.CaptchaOverlay.clearCancelHook();
        mikeyomibridge.CaptchaOverlay.hide();
    }
}
