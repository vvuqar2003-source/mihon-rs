package mikeyomibridge;

import kotlin.Unit;
import kotlinx.serialization.json.Json;

/** App-wide kotlinx.serialization Json instance (lenient, ignores unknown keys like Mikeyomi's). */
public final class JsonHolder {
    public static final Json JSON = create();

    private JsonHolder() {
    }

    private static Json create() {
        try {
            return kotlinx.serialization.json.JsonKt.Json(Json.Default, builder -> {
                builder.setIgnoreUnknownKeys(true);
                builder.setExplicitNulls(false);
                builder.setCoerceInputValues(true);
                builder.setEncodeDefaults(false);
                return Unit.INSTANCE;
            });
        } catch (Throwable error) {
            System.err.println("[bridge] falling back to Json.Default: " + error);
            return Json.Default;
        }
    }
}
