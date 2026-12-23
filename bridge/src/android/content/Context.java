package android.content;

import android.os.Bundle;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

public class Context {
    public static final int MODE_PRIVATE = 0;
    public static final int MODE_APPEND = 32768;

    private static final Map<String, SharedPreferences> PREFS = new ConcurrentHashMap<>();

    public String getPackageName() {
        return "mikeyomi.rs";
    }

    public SharedPreferences getSharedPreferences(String name, int mode) {
        return PREFS.computeIfAbsent(name == null ? "default" : name, key -> new SharedPreferencesImpl());
    }

    public Context getApplicationContext() {
        return this;
    }

    public void startActivity(Intent intent) {
    }

    public void startActivity(Intent intent, Bundle options) {
    }
}
