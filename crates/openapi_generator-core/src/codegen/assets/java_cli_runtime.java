/*
{{BANNER}}
 */

package {{BASE_PKG}};

import java.io.IOException;
import java.net.URI;
import java.net.URLEncoder;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Zero-dependency JDK 21 CLI runtime using {@link java.net.http.HttpClient}.
 */
public final class CliRuntime {
    private static final Set<String> RESTRICTED_HEADERS = Set.of(
        "connection",
        "content-length",
        "expect",
        "host",
        "upgrade"
    );

    public record ParamSpec(
        String wireName,
        String flagName,
        String location,
        String valueType,
        boolean required,
        boolean isArray,
        String delimiter
    ) {}

    public record ApiKeyScheme(String name, String location) {}

    public record CommandSpec(
        String name,
        List<String> aliases,
        String method,
        String path,
        String summary,
        List<ParamSpec> params,
        String bodyKind,
        String bodyContentType,
        boolean bodyRequired,
        List<ApiKeyScheme> apiKeySchemes
    ) {}

    private static final class GlobalOptions {
        String baseUrl;
        String bearerToken;
        String basicAuth;
        String apiKey;
        String apiKeyHeader;
        final Map<String, String> extraHeaders = new LinkedHashMap<>();
        long timeoutMs = 30_000L;
    }

    private static final class ParsedArgs {
        final GlobalOptions global = new GlobalOptions();
        String subcommand = "";
        boolean help = false;
        final Map<String, List<String>> flags = new LinkedHashMap<>();
        String bodyJson = "";
        boolean hasBodyJson = false;
        String bodyFile = "";
        boolean hasBodyFile = false;
    }

    private CliRuntime() {}

    public static int run(
        String binName,
        String apiTitle,
        String apiVersion,
        String defaultBaseUrl,
        List<CommandSpec> commands,
        String[] argv
    ) {
        ParsedArgs parsed;
        try {
            parsed = parseArgs(argv, defaultBaseUrl);
        } catch (IllegalArgumentException e) {
            System.err.println("error: " + e.getMessage());
            return 2;
        }

        String sub = parsed.subcommand;
        if (sub.isEmpty() || "help".equals(sub)) {
            printRootHelp(binName, apiTitle, apiVersion, defaultBaseUrl, commands);
            return 0;
        }
        if ("version".equals(sub)) {
            System.out.println(apiTitle + " " + apiVersion);
            return 0;
        }
        if ("list-commands".equals(sub)) {
            List<String> names = new ArrayList<>();
            for (CommandSpec cmd : commands) {
                names.add(cmd.name());
            }
            Collections.sort(names);
            for (String n : names) {
                System.out.println(n);
            }
            return 0;
        }

        for (CommandSpec cmd : commands) {
            if (cmd.name().equals(sub) || cmd.aliases().contains(sub)) {
                return executeCommand(cmd, parsed);
            }
        }

        System.err.println(
            "error: unknown subcommand \"" + sub + "\" (run `" + binName + " --help` for usage)"
        );
        return 2;
    }

    private static String envOrEmpty(String name) {
        String val = System.getenv(name);
        return val == null ? "" : val;
    }

    private static String trimTrailingSlashes(String raw) {
        String s = raw == null ? "" : raw.trim();
        while (s.endsWith("/")) {
            s = s.substring(0, s.length() - 1);
        }
        return s;
    }

    private static ParsedArgs parseArgs(String[] args, String defaultBaseUrl) {
        ParsedArgs out = new ParsedArgs();
        String envBase = trimTrailingSlashes(envOrEmpty("OPENAPI_BASE_URL"));
        String fallbackBase = trimTrailingSlashes(defaultBaseUrl);
        out.global.baseUrl = !envBase.isEmpty()
            ? envBase
            : (!fallbackBase.isEmpty() ? fallbackBase : "http://127.0.0.1:8080");
        out.global.bearerToken = envOrEmpty("OPENAPI_BEARER_TOKEN");
        out.global.basicAuth = envOrEmpty("OPENAPI_BASIC_AUTH");
        out.global.apiKey = envOrEmpty("OPENAPI_API_KEY");
        out.global.apiKeyHeader = envOrEmpty("OPENAPI_API_KEY_HEADER");

        int len = args == null ? 0 : args.length;
        for (int i = 0; i < len; i++) {
            String arg = args[i];
            if ("-h".equals(arg) || "--help".equals(arg)) {
                out.help = true;
                continue;
            }
            if (!arg.startsWith("-")) {
                if (out.subcommand.isEmpty()) {
                    out.subcommand = arg;
                    continue;
                }
                throw new IllegalArgumentException("unexpected positional argument \"" + arg + "\"");
            }

            String flagName = arg;
            boolean hasInline = false;
            String inlineVal = "";
            int eq = arg.indexOf('=');
            if (eq >= 0) {
                flagName = arg.substring(0, eq);
                inlineVal = arg.substring(eq + 1);
                hasInline = true;
            }

            String val;
            if (hasInline) {
                val = inlineVal;
            } else if (i + 1 < len) {
                val = args[++i];
            } else {
                throw new IllegalArgumentException("missing value for " + flagName);
            }

            switch (flagName) {
                case "--base-url" -> out.global.baseUrl = trimTrailingSlashes(val);
                case "--bearer-token" -> out.global.bearerToken = val;
                case "--basic-auth" -> out.global.basicAuth = val;
                case "--api-key" -> out.global.apiKey = val;
                case "--api-key-header" -> out.global.apiKeyHeader = val;
                case "--header" -> {
                    int colon = val.indexOf(':');
                    if (colon <= 0) {
                        throw new IllegalArgumentException(
                            "invalid --header \"" + val + "\": expected Name: Value"
                        );
                    }
                    String k = val.substring(0, colon).trim();
                    String hv = val.substring(colon + 1).trim();
                    if (k.isEmpty()) {
                        throw new IllegalArgumentException("invalid --header: empty header name");
                    }
                    out.global.extraHeaders.put(k, hv);
                }
                case "--timeout-ms" -> {
                    try {
                        long ms = Long.parseLong(val.trim());
                        if (ms <= 0L) {
                            throw new IllegalArgumentException("invalid --timeout-ms \"" + val + "\"");
                        }
                        out.global.timeoutMs = ms;
                    } catch (NumberFormatException e) {
                        throw new IllegalArgumentException("invalid --timeout-ms \"" + val + "\"");
                    }
                }
                case "--body-json" -> {
                    out.bodyJson = val;
                    out.hasBodyJson = true;
                }
                case "--body-file" -> {
                    out.bodyFile = val;
                    out.hasBodyFile = true;
                }
                default -> out.flags.computeIfAbsent(flagName, k -> new ArrayList<>()).add(val);
            }
        }
        return out;
    }

    private static void validateTypedValue(String flagName, String valueType, String raw) {
        String trimmed = raw.trim();
        switch (valueType) {
            case "integer" -> {
                if (!trimmed.matches("^[+-]?\\d+$")) {
                    throw new IllegalArgumentException(
                        "invalid integer value \"" + raw + "\" for " + flagName
                    );
                }
            }
            case "number" -> {
                if (trimmed.isEmpty()) {
                    throw new IllegalArgumentException(
                        "invalid number value \"" + raw + "\" for " + flagName
                    );
                }
                try {
                    double d = Double.parseDouble(trimmed);
                    if (!Double.isFinite(d)) {
                        throw new IllegalArgumentException(
                            "invalid number value \"" + raw + "\" for " + flagName
                        );
                    }
                } catch (NumberFormatException e) {
                    throw new IllegalArgumentException(
                        "invalid number value \"" + raw + "\" for " + flagName
                    );
                }
            }
            case "boolean" -> {
                String lower = trimmed.toLowerCase(Locale.ROOT);
                if (!"true".equals(lower) && !"false".equals(lower) && !"1".equals(lower) && !"0".equals(lower)) {
                    throw new IllegalArgumentException(
                        "invalid boolean value \"" + raw + "\" for " + flagName
                    );
                }
            }
            default -> {
                // string
            }
        }
    }

    private static boolean hasHeaderIgnoreCase(Map<String, String> headers, String name) {
        String target = name.toLowerCase(Locale.ROOT);
        for (String k : headers.keySet()) {
            if (k.toLowerCase(Locale.ROOT).equals(target)) {
                return true;
            }
        }
        return false;
    }

    private static String urlEncode(String value) {
        return URLEncoder.encode(value == null ? "" : value, StandardCharsets.UTF_8)
            .replace("+", "%20");
    }

    private static byte[] loadBodyBytes(ParsedArgs parsed) throws IOException {
        if (parsed.hasBodyJson) {
            if ("-".equals(parsed.bodyJson)) {
                return System.in.readAllBytes();
            }
            return parsed.bodyJson.getBytes(StandardCharsets.UTF_8);
        }
        if (parsed.hasBodyFile) {
            return Files.readAllBytes(Path.of(parsed.bodyFile));
        }
        return null;
    }

    private static void printCommandHelp(CommandSpec cmd) {
        System.out.printf("Subcommand: %s (%s %s)%n", cmd.name(), cmd.method(), cmd.path());
        if (!cmd.summary().isEmpty()) {
            System.out.println("  " + cmd.summary());
        }
        if (!cmd.params().isEmpty()) {
            System.out.println("\nParameters:");
            for (ParamSpec p : cmd.params()) {
                String req = p.required() ? "required" : "optional";
                System.out.printf(
                    "  %s <%s> (%s, %s: %s)%n",
                    p.flagName(),
                    p.valueType(),
                    req,
                    p.location(),
                    p.wireName()
                );
            }
        }
        if (!cmd.bodyKind().isEmpty()) {
            String req = cmd.bodyRequired() ? "required" : "optional";
            System.out.printf(
                "%nRequest Body:%n  --body-json <JSON|-> / --body-file <PATH> (%s, %s)%n",
                req,
                cmd.bodyKind()
            );
        }
    }

    private static void printRootHelp(
        String binName,
        String apiTitle,
        String apiVersion,
        String defaultBaseUrl,
        List<CommandSpec> commands
    ) {
        System.out.printf("%s (%s) — JDK 21 CLI Client%n%n", apiTitle, apiVersion);
        System.out.printf("USAGE:%n  java -cp classes %s <SUBCOMMAND> [FLAGS]%n%n", binName);
        System.out.println("GLOBAL FLAGS:");
        System.out.printf(
            "  --base-url <URL>          Target API base URL (default: %s, env: OPENAPI_BASE_URL)%n",
            defaultBaseUrl
        );
        System.out.println("  --bearer-token <TOKEN>    Bearer auth token (env: OPENAPI_BEARER_TOKEN)");
        System.out.println("  --api-key <KEY>           API key value (env: OPENAPI_API_KEY)");
        System.out.println("  --api-key-header <NAME>   Override API key header name (default: X-API-Key)");
        System.out.println("  --basic-auth <USER:PASS>  HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)");
        System.out.println("  --header <Name: Value>    Extra HTTP header (repeatable)");
        System.out.println("  --timeout-ms <MS>         HTTP request timeout in milliseconds (default: 30000)");
        System.out.println("  -h, --help                Print help information");
        System.out.println("\nBUILT-IN COMMANDS:");
        System.out.println("  list-commands             List all available subcommands");
        System.out.println("  version                   Print API version");
        System.out.printf("%nOPERATIONS (%d):%n", commands.size());
        for (CommandSpec c : commands) {
            System.out.printf("  %-32s %s %s%n", c.name(), c.method(), c.path());
        }
    }

    private static int executeCommand(CommandSpec cmd, ParsedArgs parsed) {
        if (parsed.help) {
            printCommandHelp(cmd);
            return 0;
        }

        String resolvedPath = cmd.path();
        List<String[]> queryPairs = new ArrayList<>();
        Map<String, String> headers = new LinkedHashMap<>(parsed.global.extraHeaders);
        List<String> cookies = new ArrayList<>();
        List<String[]> formPairs = new ArrayList<>();

        for (ParamSpec p : cmd.params()) {
            List<String> vals = parsed.flags.getOrDefault(p.flagName(), List.of());
            for (String v : vals) {
                try {
                    validateTypedValue(p.flagName(), p.valueType(), v);
                } catch (IllegalArgumentException e) {
                    System.err.println("error: " + e.getMessage());
                    return 2;
                }
            }
            if (p.required() && vals.isEmpty()) {
                System.err.printf(
                    "error: missing required %s parameter %s%n",
                    p.location(),
                    p.flagName()
                );
                return 2;
            }
            if (vals.isEmpty()) {
                continue;
            }

            switch (p.location()) {
                case "path" -> {
                    String placeholder = "{" + p.wireName() + "}";
                    resolvedPath = resolvedPath.replace(placeholder, urlEncode(vals.get(0)));
                }
                case "query" -> {
                    if (p.isArray() && !p.delimiter().isEmpty()) {
                        queryPairs.add(new String[] { p.wireName(), String.join(p.delimiter(), vals) });
                    } else if (p.isArray()) {
                        for (String v : vals) {
                            queryPairs.add(new String[] { p.wireName(), v });
                        }
                    } else {
                        queryPairs.add(new String[] { p.wireName(), vals.get(0) });
                    }
                }
                case "header" -> {
                    if (p.isArray()) {
                        String delim = p.delimiter().isEmpty() ? "," : p.delimiter();
                        headers.put(p.wireName(), String.join(delim, vals));
                    } else {
                        headers.put(p.wireName(), vals.get(0));
                    }
                }
                case "cookie" -> cookies.add(p.wireName() + "=" + urlEncode(vals.get(0)));
                case "form" -> {
                    for (String v : vals) {
                        formPairs.add(new String[] { p.wireName(), v });
                    }
                }
                default -> {
                    // ignore unknown location
                }
            }
        }

        if (!parsed.global.bearerToken.isEmpty() && !hasHeaderIgnoreCase(headers, "Authorization")) {
            headers.put("Authorization", "Bearer " + parsed.global.bearerToken);
        }
        if (!parsed.global.basicAuth.isEmpty() && !hasHeaderIgnoreCase(headers, "Authorization")) {
            String encoded = Base64.getEncoder()
                .encodeToString(parsed.global.basicAuth.getBytes(StandardCharsets.UTF_8));
            headers.put("Authorization", "Basic " + encoded);
        }
        if (!parsed.global.apiKey.isEmpty()) {
            if (!cmd.apiKeySchemes().isEmpty()) {
                for (ApiKeyScheme scheme : cmd.apiKeySchemes()) {
                    if ("query".equals(scheme.location())) {
                        queryPairs.add(new String[] { scheme.name(), parsed.global.apiKey });
                    } else if ("cookie".equals(scheme.location())) {
                        cookies.add(scheme.name() + "=" + urlEncode(parsed.global.apiKey));
                    } else {
                        String hdr = !parsed.global.apiKeyHeader.isEmpty()
                            ? parsed.global.apiKeyHeader
                            : scheme.name();
                        headers.put(hdr, parsed.global.apiKey);
                    }
                }
            } else {
                String hdr = !parsed.global.apiKeyHeader.isEmpty()
                    ? parsed.global.apiKeyHeader
                    : "X-API-Key";
                headers.put(hdr, parsed.global.apiKey);
            }
        }

        if (!cookies.isEmpty() && !hasHeaderIgnoreCase(headers, "Cookie")) {
            headers.put("Cookie", String.join("; ", cookies));
        }

        byte[] loadedBody;
        try {
            loadedBody = loadBodyBytes(parsed);
        } catch (IOException e) {
            System.err.println("error: failed to read request body: " + e.getMessage());
            return 2;
        }
        boolean hasBody = loadedBody != null;

        byte[] requestBody = null;
        switch (cmd.bodyKind()) {
            case "json" -> {
                if (hasBody) {
                    String bodyStr = new String(loadedBody, StandardCharsets.UTF_8);
                    try {
                        JsonPretty.parseStrict(bodyStr);
                    } catch (IllegalArgumentException e) {
                        System.err.println("error: invalid --body-json payload: malformed JSON");
                        return 2;
                    }
                    String ct = !cmd.bodyContentType().isEmpty()
                        ? cmd.bodyContentType()
                        : "application/json";
                    if (!hasHeaderIgnoreCase(headers, "Content-Type")) {
                        headers.put("Content-Type", ct);
                    }
                    requestBody = loadedBody;
                } else if (cmd.bodyRequired()) {
                    System.err.println(
                        "error: missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)"
                    );
                    return 2;
                }
            }
            case "text", "binary" -> {
                if (hasBody) {
                    String ct = !cmd.bodyContentType().isEmpty()
                        ? cmd.bodyContentType()
                        : "application/octet-stream";
                    if (!hasHeaderIgnoreCase(headers, "Content-Type")) {
                        headers.put("Content-Type", ct);
                    }
                    requestBody = loadedBody;
                } else if (cmd.bodyRequired()) {
                    System.err.println(
                        "error: missing required request body (pass --body-json or --body-file)"
                    );
                    return 2;
                }
            }
            case "form", "multipart" -> {
                if (hasBody) {
                    String ct = !cmd.bodyContentType().isEmpty()
                        ? cmd.bodyContentType()
                        : "application/x-www-form-urlencoded";
                    if (!hasHeaderIgnoreCase(headers, "Content-Type")) {
                        headers.put("Content-Type", ct);
                    }
                    requestBody = loadedBody;
                } else if (!formPairs.isEmpty()) {
                    if (!hasHeaderIgnoreCase(headers, "Content-Type")) {
                        headers.put("Content-Type", "application/x-www-form-urlencoded");
                    }
                    StringBuilder formBuf = new StringBuilder();
                    for (int i = 0; i < formPairs.size(); i++) {
                        if (i > 0) {
                            formBuf.append('&');
                        }
                        formBuf.append(urlEncode(formPairs.get(i)[0]))
                            .append('=')
                            .append(urlEncode(formPairs.get(i)[1]));
                    }
                    requestBody = formBuf.toString().getBytes(StandardCharsets.UTF_8);
                } else if (cmd.bodyRequired()) {
                    System.err.println("error: missing required form body");
                    return 2;
                }
            }
            default -> {
                if (hasBody) {
                    if (!hasHeaderIgnoreCase(headers, "Content-Type")) {
                        headers.put("Content-Type", "application/json");
                    }
                    requestBody = loadedBody;
                }
            }
        }

        if (!resolvedPath.startsWith("/")) {
            resolvedPath = "/" + resolvedPath;
        }
        String baseUrl = trimTrailingSlashes(parsed.global.baseUrl);
        if (baseUrl.isEmpty()) {
            baseUrl = "http://127.0.0.1:8080";
        }
        StringBuilder targetUrl = new StringBuilder(baseUrl).append(resolvedPath);
        if (!queryPairs.isEmpty()) {
            targetUrl.append(targetUrl.indexOf("?") >= 0 ? '&' : '?');
            for (int i = 0; i < queryPairs.size(); i++) {
                if (i > 0) {
                    targetUrl.append('&');
                }
                targetUrl.append(urlEncode(queryPairs.get(i)[0]))
                    .append('=')
                    .append(urlEncode(queryPairs.get(i)[1]));
            }
        }

        if (!hasHeaderIgnoreCase(headers, "Accept")) {
            headers.put("Accept", "application/json, */*;q=0.8");
        }
        if (!hasHeaderIgnoreCase(headers, "User-Agent")) {
            headers.put("User-Agent", "openapi-generator-rs-java-cli/0.2.0");
        }

        Duration timeout = Duration.ofMillis(Math.max(500L, parsed.global.timeoutMs));
        HttpRequest.BodyPublisher publisher = requestBody != null
            ? HttpRequest.BodyPublishers.ofByteArray(requestBody)
            : HttpRequest.BodyPublishers.noBody();

        HttpRequest.Builder reqBuilder;
        try {
            reqBuilder = HttpRequest.newBuilder(URI.create(targetUrl.toString()))
                .timeout(timeout)
                .method(cmd.method().toUpperCase(Locale.ROOT), publisher);
        } catch (IllegalArgumentException e) {
            System.err.println("error: invalid request URL or method: " + e.getMessage());
            return 2;
        }

        for (Map.Entry<String, String> entry : headers.entrySet()) {
            String k = entry.getKey().replace("\r", "").replace("\n", "").trim();
            String v = entry.getValue().replace("\r", "").replace("\n", "");
            if (!k.isEmpty() && !RESTRICTED_HEADERS.contains(k.toLowerCase(Locale.ROOT))) {
                reqBuilder.header(k, v);
            }
        }

        HttpResponse<String> resp;
        try (HttpClient client = HttpClient.newBuilder()
            .version(HttpClient.Version.HTTP_1_1)
            .connectTimeout(timeout)
            .build()) {
            resp = client.send(reqBuilder.build(), HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        } catch (IOException e) {
            System.err.println("error: HTTP request failed: " + e.getMessage());
            return 1;
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            System.err.println("error: HTTP request interrupted: " + e.getMessage());
            return 1;
        }

        int statusCode = resp.statusCode();
        String formatted = formatBody(resp.body());

        if (statusCode >= 400) {
            if (!formatted.isEmpty()) {
                System.err.println("HTTP " + statusCode + "\n" + formatted);
            } else {
                System.err.println("HTTP " + statusCode);
            }
            return 1;
        }

        if (!formatted.isEmpty()) {
            System.out.println(formatted);
        }
        return 0;
    }

    public static String formatBody(String raw) {
        if (raw == null) {
            return "";
        }
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) {
            return "";
        }
        try {
            Object parsed = JsonPretty.parseStrict(trimmed);
            return JsonPretty.prettyPrint(parsed);
        } catch (IllegalArgumentException e) {
            return trimmed;
        }
    }

    /**
     * Minimal zero-dependency RFC 8259 JSON parser and 2-space pretty printer.
     */
    private static final class JsonPretty {
        private static final char OPEN_BRACE = 123;
        private static final char CLOSE_BRACE = 125;
        private final String src;
        private int pos;

        private JsonPretty(String src) {
            this.src = src;
        }

        static Object parseStrict(String raw) {
            JsonPretty p = new JsonPretty(raw);
            Object v = p.parseValue();
            p.skipWs();
            if (p.pos != p.src.length()) {
                throw new IllegalArgumentException("trailing characters in JSON");
            }
            return v;
        }

        static String prettyPrint(Object value) {
            StringBuilder sb = new StringBuilder();
            writePretty(sb, value, 0);
            return sb.toString();
        }

        private static void indent(StringBuilder sb, int level) {
            for (int i = 0; i < level; i++) {
                sb.append("  ");
            }
        }

        private static void writePretty(StringBuilder sb, Object value, int level) {
            if (value == null) {
                sb.append("null");
            } else if (value instanceof String s) {
                writeJsonString(sb, s);
            } else if (value instanceof Boolean || value instanceof Number) {
                sb.append(value);
            } else if (value instanceof RawNumber rn) {
                sb.append(rn.lexeme);
            } else if (value instanceof Map<?, ?> map) {
                if (map.isEmpty()) {
                    sb.append("{}");
                    return;
                }
                sb.append("{\n");
                int idx = 0;
                int size = map.size();
                for (Map.Entry<?, ?> e : map.entrySet()) {
                    indent(sb, level + 1);
                    writeJsonString(sb, String.valueOf(e.getKey()));
                    sb.append(": ");
                    writePretty(sb, e.getValue(), level + 1);
                    if (++idx < size) {
                        sb.append(',');
                    }
                    sb.append('\n');
                }
                indent(sb, level);
                sb.append('}');
            } else if (value instanceof List<?> list) {
                if (list.isEmpty()) {
                    sb.append("[]");
                    return;
                }
                sb.append("[\n");
                for (int i = 0; i < list.size(); i++) {
                    indent(sb, level + 1);
                    writePretty(sb, list.get(i), level + 1);
                    if (i + 1 < list.size()) {
                        sb.append(',');
                    }
                    sb.append('\n');
                }
                indent(sb, level);
                sb.append(']');
            } else {
                writeJsonString(sb, String.valueOf(value));
            }
        }

        private static void writeJsonString(StringBuilder sb, String s) {
            sb.append('"');
            for (int i = 0; i < s.length(); i++) {
                char c = s.charAt(i);
                switch (c) {
                    case '"' -> sb.append("\\\"");
                    case '\\' -> sb.append("\\\\");
                    case '\b' -> sb.append("\\b");
                    case '\f' -> sb.append("\\f");
                    case '\n' -> sb.append("\\n");
                    case '\r' -> sb.append("\\r");
                    case '\t' -> sb.append("\\t");
                    default -> {
                        if (c < 0x20) {
                            sb.append(String.format("\\u%04x", (int) c));
                        } else {
                            sb.append(c);
                        }
                    }
                }
            }
            sb.append('"');
        }

        private record RawNumber(String lexeme) {}

        private void skipWs() {
            while (pos < src.length()) {
                char c = src.charAt(pos);
                if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
                    pos++;
                } else {
                    break;
                }
            }
        }

        private Object parseValue() {
            skipWs();
            if (pos >= src.length()) {
                throw new IllegalArgumentException("unexpected end of JSON");
            }
            char c = src.charAt(pos);
            return switch (c) {
                case OPEN_BRACE -> parseObject();
                case '[' -> parseArray();
                case '"' -> parseString();
                case 't' -> {
                    expectLiteral("true");
                    yield Boolean.TRUE;
                }
                case 'f' -> {
                    expectLiteral("false");
                    yield Boolean.FALSE;
                }
                case 'n' -> {
                    expectLiteral("null");
                    yield null;
                }
                default -> parseNumber();
            };
        }

        private Map<String, Object> parseObject() {
            pos++;
            Map<String, Object> map = new LinkedHashMap<>();
            skipWs();
            if (pos < src.length() && src.charAt(pos) == CLOSE_BRACE) {
                pos++;
                return map;
            }
            while (true) {
                skipWs();
                if (pos >= src.length() || src.charAt(pos) != '"') {
                    throw new IllegalArgumentException("expected JSON object key");
                }
                String key = parseString();
                skipWs();
                if (pos >= src.length() || src.charAt(pos) != ':') {
                    throw new IllegalArgumentException("expected ':' in JSON object");
                }
                pos++;
                Object val = parseValue();
                map.put(key, val);
                skipWs();
                if (pos < src.length() && src.charAt(pos) == ',') {
                    pos++;
                } else if (pos < src.length() && src.charAt(pos) == CLOSE_BRACE) {
                    pos++;
                    return map;
                } else {
                    throw new IllegalArgumentException("unterminated JSON object");
                }
            }
        }

        private List<Object> parseArray() {
            pos++;
            List<Object> list = new ArrayList<>();
            skipWs();
            if (pos < src.length() && src.charAt(pos) == ']') {
                pos++;
                return list;
            }
            while (true) {
                list.add(parseValue());
                skipWs();
                if (pos < src.length() && src.charAt(pos) == ',') {
                    pos++;
                } else if (pos < src.length() && src.charAt(pos) == ']') {
                    pos++;
                    return list;
                } else {
                    throw new IllegalArgumentException("unterminated JSON array");
                }
            }
        }

        private String parseString() {
            pos++;
            StringBuilder sb = new StringBuilder();
            while (pos < src.length()) {
                char c = src.charAt(pos++);
                if (c == '"') {
                    return sb.toString();
                }
                if (c < 0x20) {
                    throw new IllegalArgumentException("unescaped control character in JSON string");
                }
                if (c == '\\') {
                    if (pos >= src.length()) {
                        throw new IllegalArgumentException("unterminated escape in JSON string");
                    }
                    char esc = src.charAt(pos++);
                    switch (esc) {
                        case '"' -> sb.append('"');
                        case '\\' -> sb.append('\\');
                        case '/' -> sb.append('/');
                        case 'b' -> sb.append('\b');
                        case 'f' -> sb.append('\f');
                        case 'n' -> sb.append('\n');
                        case 'r' -> sb.append('\r');
                        case 't' -> sb.append('\t');
                        case 'u' -> {
                            if (pos + 4 > src.length()) {
                                throw new IllegalArgumentException("truncated unicode escape");
                            }
                            int code = Integer.parseInt(src.substring(pos, pos + 4), 16);
                            sb.append((char) code);
                            pos += 4;
                        }
                        default -> throw new IllegalArgumentException("invalid escape: \\" + esc);
                    }
                } else {
                    sb.append(c);
                }
            }
            throw new IllegalArgumentException("unterminated JSON string");
        }

        private RawNumber parseNumber() {
            int start = pos;
            if (pos < src.length() && src.charAt(pos) == '-') {
                pos++;
            }
            if (pos >= src.length()) {
                throw new IllegalArgumentException("invalid JSON number");
            }
            char first = src.charAt(pos);
            if (first == '0') {
                pos++;
            } else if (first >= '1' && first <= '9') {
                while (pos < src.length() && src.charAt(pos) >= '0' && src.charAt(pos) <= '9') {
                    pos++;
                }
            } else {
                throw new IllegalArgumentException("invalid JSON number at position " + pos);
            }
            if (pos < src.length() && src.charAt(pos) == '.') {
                pos++;
                int fracStart = pos;
                while (pos < src.length() && src.charAt(pos) >= '0' && src.charAt(pos) <= '9') {
                    pos++;
                }
                if (pos == fracStart) {
                    throw new IllegalArgumentException("invalid JSON fraction");
                }
            }
            if (pos < src.length() && (src.charAt(pos) == 'e' || src.charAt(pos) == 'E')) {
                pos++;
                if (pos < src.length() && (src.charAt(pos) == '+' || src.charAt(pos) == '-')) {
                    pos++;
                }
                int expStart = pos;
                while (pos < src.length() && src.charAt(pos) >= '0' && src.charAt(pos) <= '9') {
                    pos++;
                }
                if (pos == expStart) {
                    throw new IllegalArgumentException("invalid JSON exponent");
                }
            }
            return new RawNumber(src.substring(start, pos));
        }

        private void expectLiteral(String lit) {
            if (src.startsWith(lit, pos)) {
                pos += lit.length();
            } else {
                throw new IllegalArgumentException("invalid JSON literal at position " + pos);
            }
        }
    }
}
