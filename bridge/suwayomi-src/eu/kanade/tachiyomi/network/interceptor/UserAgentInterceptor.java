package eu.kanade.tachiyomi.network.interceptor;

import java.io.IOException;
import kotlin.jvm.functions.Function0;
import mikeyomibridge.WebViewSession;
import okhttp3.Interceptor;
import okhttp3.Request;
import okhttp3.Response;

public final class UserAgentInterceptor implements Interceptor {
    private final Function0<String> provider;

    public UserAgentInterceptor(Function0<String> provider) {
        this.provider = provider;
    }

    @Override
    public Response intercept(Chain chain) throws IOException {
        Request request = chain.request();
        WebViewSession session = WebViewSession.forUrl(request.url());
        String agent = request.header("User-Agent");
        if (session != null) {
            request = request.newBuilder().header("User-Agent", session.userAgent).build();
        } else if (agent == null || agent.isBlank()) {
            request = request.newBuilder().header("User-Agent", provider.invoke()).build();
        }
        Response response = chain.proceed(request);
        if (session != null && System.getenv("MIKEYOMI_BRIDGE_LOG") != null && response.networkResponse() != null) {
            Request sent = response.networkResponse().request();
            String header = sent.header("Cookie");
            long count = session.matching(sent.url()).stream()
                    .filter(c -> header != null && header.contains(c.name() + "=" + c.value())).count();
            System.err.println("[webview] OkHttp " + sent.url().host() + " HTTP " + response.code()
                    + " attached " + count + " synced cookies; matching User-Agent="
                    + session.userAgent.equals(sent.header("User-Agent")));
        }
        return response;
    }
}
