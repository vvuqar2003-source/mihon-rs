package android.app;

import android.content.Context;
import android.content.ContextWrapper;
import android.view.Window;

/**
 * Working stand-in for Android's Activity (the android-jar stub throws "Stub!"). TachiyomiX's
 * WebView captcha overlay asks the ActivityTracker for the current foreground Activity when
 * Turnstile needs user interaction; SuwayomiMain registers this Activity with the Application's
 * lifecycle callbacks when a captcha UI client (the mikeyomi window) is connected.
 */
public class Activity extends ContextWrapper {
    /** The embedded runtime's Application/Context instance (set by SuwayomiMain). */
    public static volatile Context embeddedContext;

    private boolean destroyed;

    public Activity() {
        super(embeddedContext);
    }

    public final Application getApplication() {
        return (Application) embeddedContext;
    }

    public Window getWindow() {
        return null;
    }

    public boolean isFinishing() {
        return false;
    }

    public boolean isDestroyed() {
        return destroyed;
    }

    public void finish() {
        destroyed = true;
    }

    public void runOnUiThread(Runnable action) {
        if (action != null) {
            action.run();
        }
    }

    public void setContentView(android.view.View view) {
    }

    public void setContentView(int layoutResID) {
    }
}
