package mikeyomibridge;

import com.sun.net.httpserver.HttpServer;
import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.net.InetSocketAddress;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import kotlinx.serialization.json.Json;
import kotlinx.serialization.json.JsonArray;

/** Run with the compiled suwayomi-classes, Suwayomi jar and xmlpull on the classpath. */
public final class WebViewRestartTest {
    private static final String AGENT = "Mikeyomi browser test";
    private static final Path DATA = Path.of(System.getenv("MIKEYOMI_DATA_DIR"));

    public static void main(String[] args) throws Exception {
        Path dir = Files.createDirectories(DATA.resolve("webview/74657374/profile")).getParent();
        HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        AtomicInteger matched = new AtomicInteger();
        server.createContext("/", exchange -> {
            String cookie = exchange.getRequestHeaders().getFirst("Cookie");
            String agent = exchange.getRequestHeaders().getFirst("User-Agent");
            if ("session=secret".equals(cookie) && AGENT.equals(agent)) matched.incrementAndGet();
            int status = Integer.parseInt(exchange.getRequestURI().getPath().substring(1));
            exchange.sendResponseHeaders(status, -1);
            exchange.close();
        });
        server.start();
        try {
            try (Worker worker = new Worker()) {
                worker.fetch(server, 200);
                JsonArray cookies = (JsonArray) Json.Default.parseToJsonElement("""
                        [{"domain":"127.0.0.1","name":"session","value":"secret","path":"/",
                          "secure":false,"httpOnly":true,"sameSite":"Lax"},
                         {"domain":"127.0.0.1","name":"private","value":"other","path":"/private",
                          "secure":false,"httpOnly":true}]
                        """);
                WebViewSession.save(dir.resolve("session.json"), "127.0.0.1", AGENT, cookies);
                worker.command("reload-webview", true);
                worker.fetch(server, 401);
                if (matched.get() != 2) throw new AssertionError("Live sync failed");
            }
            try (Worker worker = new Worker()) {
                worker.fetch(server, 403);
                worker.fetch(server, 200);
                if (matched.get() != 5) throw new AssertionError("Restart lost session");
                WebViewSession.main(new String[]{"clear", "test"});
                worker.command("reload-webview", true);
                worker.fetch(server, 200);
                if (matched.get() != 5 || Files.exists(dir)) throw new AssertionError("Clear failed");
                Files.createDirectories(DATA.resolve("webview/616c6c/profile"));
                WebViewSession.main(new String[]{"clear-all"});
                if (Files.exists(DATA.resolve("webview"))) throw new AssertionError("Global clear failed");
            }
            System.out.println("WebView restart test passed");
        } finally {
            server.stop(0);
        }
    }

    private static final class Worker implements AutoCloseable {
        private final Process process;
        private final BufferedReader output;
        private final BufferedWriter input;

        Worker() throws Exception {
            process = new ProcessBuilder(ProcessHandle.current().info().command().orElseThrow(),
                    "-Duser.home=" + DATA, "-cp", System.getProperty("java.class.path"),
                    "mikeyomibridge.SuwayomiMain", "--server")
                    .redirectError(ProcessBuilder.Redirect.INHERIT).start();
            input = new BufferedWriter(new OutputStreamWriter(process.getOutputStream()));
            output = new BufferedReader(new InputStreamReader(process.getInputStream()));
        }

        void fetch(HttpServer server, int status) throws Exception {
            String url = "http://127.0.0.1:" + server.getAddress().getPort() + "/" + status;
            command("fetch-url", ",\"url\":\"" + url + "\",\"outFile\":"
                    + CloudflareChallengeSolver.jsonQuote(DATA.resolve("asset").toString()), status == 200);
        }

        void command(String command, boolean success) throws Exception {
            command(command, "", success);
        }

        void command(String command, String params, boolean success) throws Exception {
            input.write("{\"id\":1,\"cmd\":\"" + command + "\"" + params + "}\n");
            input.flush();
            String response = output.readLine();
            if (response == null || !response.contains("\"ok\":" + success)) throw new AssertionError(response);
        }

        public void close() throws Exception {
            try {
                command("shutdown", true);
                if (!process.waitFor(10, TimeUnit.SECONDS)) throw new AssertionError("Worker did not exit");
            } finally {
                process.destroyForcibly();
            }
        }
    }
}
