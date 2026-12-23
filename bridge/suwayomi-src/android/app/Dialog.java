package android.app;

import android.content.Context;
import android.content.DialogInterface;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;

/**
 * Working stand-in for Android's Dialog (the android-jar stub throws "Stub!"). TachiyomiX's
 * captcha overlay creates a Dialog to host the WebView; showing the dialog is the signal that
 * the user has to interact with the offscreen CEF WebView, so it starts/stops the captcha
 * overlay stream to the mikeyomi window.
 */
public class Dialog implements DialogInterface {
    private static volatile Dialog shown;

    private final Context context;
    private final Window window;
    private boolean showing;
    private OnCancelListener onCancel;
    private OnDismissListener onDismiss;

    public Dialog(Context context, int themeResId) {
        this.context = context;
        System.err.println("[captcha] Dialog ctor context=" + (context == null ? "null" : context.getClass().getName()));
        this.window = new Window(context);
        System.err.println("[captcha] Dialog ctor window made");
    }

    public Dialog(Context context) {
        this(context, 0);
    }

    public static Dialog currentShown() {
        return shown;
    }

    public Window getWindow() {
        return window;
    }

    public Context getContext() {
        return context;
    }

    public void setOnCancelListener(OnCancelListener listener) {
        this.onCancel = listener;
    }

    public void setOnDismissListener(OnDismissListener listener) {
        this.onDismiss = listener;
    }

    public void setContentView(View view) {
    }

    public void setContentView(View view, ViewGroup.LayoutParams params) {
    }

    public void setCancelable(boolean flag) {
    }

    public void setCanceledOnTouchOutside(boolean cancel) {
    }

    public void show() {
        if (showing) {
            return;
        }
        showing = true;
        shown = this;
        System.err.println("[captcha] Dialog.show -> CaptchaOverlay.enabled=" + mikeyomibridge.CaptchaOverlay.enabled());
        mikeyomibridge.CaptchaOverlay.show();
    }

    @Override
    public void dismiss() {
        if (!showing) {
            return;
        }
        showing = false;
        if (shown == this) {
            shown = null;
        }
        mikeyomibridge.CaptchaOverlay.hide();
        OnDismissListener listener = onDismiss;
        if (listener != null) {
            listener.onDismiss(this);
        }
    }

    @Override
    public void cancel() {
        OnCancelListener listener = onCancel;
        if (listener != null) {
            listener.onCancel(this);
        }
    }

    public boolean isShowing() {
        return showing;
    }
}

