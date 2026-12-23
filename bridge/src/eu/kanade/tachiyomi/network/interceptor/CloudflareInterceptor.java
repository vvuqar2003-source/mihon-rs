package eu.kanade.tachiyomi.network.interceptor;

import java.io.IOException;
import okhttp3.Interceptor;
import okhttp3.Response;

/** Placeholder for Mikeyomi's Cloudflare solver; TachiyomiX only checks that it exists in the client. */
public class CloudflareInterceptor implements Interceptor {
    @Override
    public Response intercept(Chain chain) throws IOException {
        return chain.proceed(chain.request());
    }
}
