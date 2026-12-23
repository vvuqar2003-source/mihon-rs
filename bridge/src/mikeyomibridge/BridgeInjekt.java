package mikeyomibridge;

import android.app.Application;
import android.content.Context;
import android.content.SharedPreferences;
import eu.kanade.tachiyomi.network.NetworkHelper;
import java.lang.reflect.Type;
import okhttp3.OkHttpClient;
import uy.kohesive.injekt.api.InjektScope;

/** Injekt bindings that extension jars expect from the Mikeyomi host app. */
public final class BridgeInjekt implements InjektScope {
    public static final BridgeInjekt INSTANCE = new BridgeInjekt();

    private BridgeInjekt() {
    }

    @Override
    public Object getInstance(Type type) {
        if (type == Application.class || type == Context.class) {
            return Application.getInstance();
        }
        if (type == NetworkHelper.class) {
            return NetworkHelper.INSTANCE;
        }
        if (type == OkHttpClient.class) {
            return NetworkHelper.INSTANCE.getClient();
        }
        if (type == SharedPreferences.class) {
            return Application.getInstance().getSharedPreferences("mikeyomi_prefs", Context.MODE_PRIVATE);
        }
        if (type == kotlinx.serialization.json.Json.class) {
            return mikeyomibridge.JsonHolder.JSON;
        }
        System.err.println("[bridge] no Injekt binding for " + type);
        throw new IllegalStateException("No Injekt binding for " + type);
    }
}
