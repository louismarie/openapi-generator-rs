<?php
declare(strict_types=1);

/**
{{BANNER}}
 */

namespace {{ROOT_NS}};

/**
 * Zero-dependency PHP 8.3 strict CLI runtime using built-in stream_context_create / file_get_contents.
 */
final class CliRuntime
{
    /**
     * @param list<array<string, mixed>> $commands
     * @param list<string> $argv
     */
    public static function run(
        string $binName,
        string $apiTitle,
        string $apiVersion,
        string $defaultBaseUrl,
        array $commands,
        array $argv,
    ): int {
        try {
            $parsed = self::parseArgs($argv, $defaultBaseUrl);
        } catch (\RuntimeException $e) {
            fwrite(STDERR, 'error: ' . $e->getMessage() . "\n");
            return 2;
        }

        $subcommand = $parsed['subcommand'];
        if ($subcommand === '' || $subcommand === 'help') {
            self::printRootHelp($binName, $apiTitle, $apiVersion, $defaultBaseUrl, $commands);
            return 0;
        }
        if ($subcommand === 'version') {
            fwrite(STDOUT, $apiTitle . ' ' . $apiVersion . "\n");
            return 0;
        }
        if ($subcommand === 'list-commands') {
            $names = [];
            foreach ($commands as $cmd) {
                $names[] = (string) ($cmd['name'] ?? '');
            }
            sort($names, SORT_STRING);
            foreach ($names as $n) {
                fwrite(STDOUT, $n . "\n");
            }
            return 0;
        }

        foreach ($commands as $cmd) {
            if (($cmd['name'] ?? '') === $subcommand) {
                return self::executeCommand($cmd, $parsed);
            }
            $aliases = $cmd['aliases'] ?? [];
            if (is_array($aliases) && in_array($subcommand, $aliases, true)) {
                return self::executeCommand($cmd, $parsed);
            }
        }

        fwrite(
            STDERR,
            sprintf("error: unknown subcommand %s (run `%s --help` for usage)\n", json_encode($subcommand), $binName),
        );
        return 2;
    }

    /**
     * @param list<string> $args
     * @return array{
     *     global: array{
     *         baseUrl: string,
     *         bearerToken: string,
     *         basicAuth: string,
     *         apiKey: string,
     *         apiKeyHeader: string,
     *         extraHeaders: array<string, string>,
     *         timeoutMs: int
     *     },
     *     subcommand: string,
     *     help: bool,
     *     flags: array<string, list<string>>,
     *     bodyJson: string,
     *     hasBodyJson: bool,
     *     bodyFile: string,
     *     hasBodyFile: bool
     * }
     */
    private static function parseArgs(array $args, string $defaultBaseUrl): array
    {
        $envBase = self::envStr('OPENAPI_BASE_URL');
        $baseUrl = rtrim(trim($envBase !== '' ? $envBase : $defaultBaseUrl), '/');
        if ($baseUrl === '') {
            $baseUrl = 'http://127.0.0.1:8080';
        }

        $out = [
            'global' => [
                'baseUrl' => $baseUrl,
                'bearerToken' => self::envStr('OPENAPI_BEARER_TOKEN'),
                'basicAuth' => self::envStr('OPENAPI_BASIC_AUTH'),
                'apiKey' => self::envStr('OPENAPI_API_KEY'),
                'apiKeyHeader' => self::envStr('OPENAPI_API_KEY_HEADER'),
                'extraHeaders' => [],
                'timeoutMs' => 30000,
            ],
            'subcommand' => '',
            'help' => false,
            'flags' => [],
            'bodyJson' => '',
            'hasBodyJson' => false,
            'bodyFile' => '',
            'hasBodyFile' => false,
        ];

        $count = count($args);
        for ($i = 0; $i < $count; $i++) {
            $arg = $args[$i];
            if ($arg === '-h' || $arg === '--help') {
                $out['help'] = true;
                continue;
            }
            if (!str_starts_with($arg, '-')) {
                if ($out['subcommand'] === '') {
                    $out['subcommand'] = $arg;
                    continue;
                }
                throw new \RuntimeException(sprintf('unexpected positional argument %s', json_encode($arg)));
            }

            $flagName = $arg;
            $hasInline = false;
            $inlineVal = '';
            $eqPos = strpos($arg, '=');
            if ($eqPos !== false) {
                $flagName = substr($arg, 0, $eqPos);
                $inlineVal = substr($arg, $eqPos + 1);
                $hasInline = true;
            }

            $nextVal = static function () use (&$i, $count, $args, $hasInline, $inlineVal, $flagName): string {
                if ($hasInline) {
                    return $inlineVal;
                }
                if ($i + 1 < $count) {
                    $i++;
                    return $args[$i];
                }
                throw new \RuntimeException(sprintf('missing value for %s', $flagName));
            };

            switch ($flagName) {
                case '--base-url':
                    $out['global']['baseUrl'] = rtrim(trim($nextVal()), '/');
                    break;
                case '--bearer-token':
                    $out['global']['bearerToken'] = $nextVal();
                    break;
                case '--basic-auth':
                    $out['global']['basicAuth'] = $nextVal();
                    break;
                case '--api-key':
                    $out['global']['apiKey'] = $nextVal();
                    break;
                case '--api-key-header':
                    $out['global']['apiKeyHeader'] = $nextVal();
                    break;
                case '--header':
                    $v = $nextVal();
                    $colon = strpos($v, ':');
                    if ($colon === false || $colon <= 0) {
                        throw new \RuntimeException(sprintf('invalid --header %s: expected Name: Value', json_encode($v)));
                    }
                    $k = trim(substr($v, 0, $colon));
                    $val = trim(substr($v, $colon + 1));
                    $out['global']['extraHeaders'][$k] = $val;
                    break;
                case '--timeout-ms':
                    $raw = $nextVal();
                    if (preg_match('/^\d+$/', $raw) !== 1 || (int) $raw <= 0) {
                        throw new \RuntimeException(sprintf('invalid --timeout-ms %s', json_encode($raw)));
                    }
                    $out['global']['timeoutMs'] = (int) $raw;
                    break;
                case '--body-json':
                    $out['bodyJson'] = $nextVal();
                    $out['hasBodyJson'] = true;
                    break;
                case '--body-file':
                    $out['bodyFile'] = $nextVal();
                    $out['hasBodyFile'] = true;
                    break;
                default:
                    $v = $nextVal();
                    if (!isset($out['flags'][$flagName])) {
                        $out['flags'][$flagName] = [];
                    }
                    $out['flags'][$flagName][] = $v;
                    break;
            }
        }

        return $out;
    }

    private static function envStr(string $name): string
    {
        $val = getenv($name);
        return is_string($val) ? $val : '';
    }

    private static function validateTypedValue(string $flagName, string $valueType, string $raw): void
    {
        $trimmed = trim($raw);
        switch ($valueType) {
            case 'integer':
                if (preg_match('/^[+-]?\d+$/', $trimmed) !== 1) {
                    throw new \RuntimeException(sprintf('invalid integer value %s for %s', json_encode($raw), $flagName));
                }
                break;
            case 'number':
                if ($trimmed === '' || !is_numeric($trimmed)) {
                    throw new \RuntimeException(sprintf('invalid number value %s for %s', json_encode($raw), $flagName));
                }
                break;
            case 'boolean':
                $lower = strtolower($trimmed);
                if ($lower !== 'true' && $lower !== 'false' && $lower !== '1' && $lower !== '0') {
                    throw new \RuntimeException(sprintf('invalid boolean value %s for %s', json_encode($raw), $flagName));
                }
                break;
            default:
                break;
        }
    }

    /**
     * @param array<string, mixed> $parsed
     * @return array{0: string, 1: bool}
     */
    private static function loadBodyBytes(array $parsed): array
    {
        if ($parsed['hasBodyJson'] === true) {
            $raw = (string) $parsed['bodyJson'];
            if ($raw === '-') {
                $stdin = file_get_contents('php://stdin');
                if (!is_string($stdin)) {
                    throw new \RuntimeException('failed to read stdin for --body-json -');
                }
                return [$stdin, true];
            }
            return [$raw, true];
        }
        if ($parsed['hasBodyFile'] === true) {
            $path = (string) $parsed['bodyFile'];
            $content = @file_get_contents($path);
            if (!is_string($content)) {
                throw new \RuntimeException(sprintf('failed to read --body-file %s', json_encode($path)));
            }
            return [$content, true];
        }
        return ['', false];
    }

    /**
     * @param array<string, string> $headers
     */
    private static function hasHeaderIgnoreCase(array $headers, string $name): bool
    {
        $target = strtolower($name);
        foreach ($headers as $k => $_v) {
            if (strtolower((string) $k) === $target) {
                return true;
            }
        }
        return false;
    }

    /**
     * @param array<string, mixed> $cmd
     */
    private static function printCommandHelp(array $cmd): void
    {
        $name = (string) ($cmd['name'] ?? '');
        $method = (string) ($cmd['method'] ?? '');
        $path = (string) ($cmd['path'] ?? '');
        $summary = (string) ($cmd['summary'] ?? '');
        fwrite(STDOUT, sprintf("Subcommand: %s (%s %s)\n", $name, $method, $path));
        if ($summary !== '') {
            fwrite(STDOUT, "  {$summary}\n");
        }
        $params = $cmd['params'] ?? [];
        if (is_array($params) && $params !== []) {
            fwrite(STDOUT, "\nParameters:\n");
            foreach ($params as $p) {
                if (!is_array($p)) {
                    continue;
                }
                $req = ($p['required'] ?? false) === true ? 'required' : 'optional';
                fwrite(
                    STDOUT,
                    sprintf(
                        "  %s <%s> (%s, %s: %s)\n",
                        (string) ($p['flagName'] ?? ''),
                        (string) ($p['valueType'] ?? 'string'),
                        $req,
                        (string) ($p['location'] ?? ''),
                        (string) ($p['wireName'] ?? ''),
                    ),
                );
            }
        }
        $bodyKind = (string) ($cmd['bodyKind'] ?? '');
        if ($bodyKind !== '') {
            $req = ($cmd['bodyRequired'] ?? false) === true ? 'required' : 'optional';
            fwrite(
                STDOUT,
                sprintf("\nRequest Body:\n  --body-json <JSON|-> / --body-file <PATH> (%s, %s)\n", $req, $bodyKind),
            );
        }
    }

    /**
     * @param list<array<string, mixed>> $commands
     */
    private static function printRootHelp(
        string $binName,
        string $apiTitle,
        string $apiVersion,
        string $defaultBaseUrl,
        array $commands,
    ): void {
        fwrite(STDOUT, sprintf("%s (%s) — PHP 8.3 CLI Client\n\n", $apiTitle, $apiVersion));
        fwrite(STDOUT, sprintf("USAGE:\n  php %s <SUBCOMMAND> [FLAGS]\n\n", $binName));
        fwrite(STDOUT, "GLOBAL FLAGS:\n");
        fwrite(
            STDOUT,
            sprintf("  --base-url <URL>          Target API base URL (default: %s, env: OPENAPI_BASE_URL)\n", $defaultBaseUrl),
        );
        fwrite(STDOUT, "  --bearer-token <TOKEN>    Bearer auth token (env: OPENAPI_BEARER_TOKEN)\n");
        fwrite(STDOUT, "  --api-key <KEY>           API key value (env: OPENAPI_API_KEY)\n");
        fwrite(STDOUT, "  --api-key-header <NAME>   Override API key header name (default: X-API-Key)\n");
        fwrite(STDOUT, "  --basic-auth <USER:PASS>  HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)\n");
        fwrite(STDOUT, "  --header <Name: Value>    Extra HTTP header (repeatable)\n");
        fwrite(STDOUT, "  --timeout-ms <MS>         HTTP request timeout in milliseconds (default: 30000)\n");
        fwrite(STDOUT, "  -h, --help                Print help information\n");
        fwrite(STDOUT, "\nBUILT-IN COMMANDS:\n");
        fwrite(STDOUT, "  list-commands             List all available subcommands\n");
        fwrite(STDOUT, "  version                   Print API version\n");
        fwrite(STDOUT, sprintf("\nOPERATIONS (%d):\n", count($commands)));
        foreach ($commands as $c) {
            fwrite(
                STDOUT,
                sprintf(
                    "  %-32s %s %s\n",
                    (string) ($c['name'] ?? ''),
                    (string) ($c['method'] ?? ''),
                    (string) ($c['path'] ?? ''),
                ),
            );
        }
    }

    public static function formatBody(string $raw): string
    {
        $trimmed = trim($raw);
        if ($trimmed === '') {
            return '';
        }
        try {
            $decoded = json_decode($trimmed, false, 512, JSON_THROW_ON_ERROR);
            $pretty = json_encode($decoded, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
            if (is_string($pretty)) {
                return $pretty;
            }
        } catch (\JsonException) {
            // Non-JSON payload; return raw trimmed text.
        }
        return $trimmed;
    }

    /**
     * @param array<string, mixed> $cmd
     * @param array<string, mixed> $parsed
     */
    private static function executeCommand(array $cmd, array $parsed): int
    {
        if (($parsed['help'] ?? false) === true) {
            self::printCommandHelp($cmd);
            return 0;
        }

        /** @var array<string, mixed> $global */
        $global = is_array($parsed['global'] ?? null) ? $parsed['global'] : [];
        /** @var array<string, list<string>> $flags */
        $flags = is_array($parsed['flags'] ?? null) ? $parsed['flags'] : [];

        $resolvedPath = (string) ($cmd['path'] ?? '/');
        /** @var list<array{0: string, 1: string}> $queryPairs */
        $queryPairs = [];
        /** @var array<string, string> $headers */
        $headers = [];
        if (is_array($global['extraHeaders'] ?? null)) {
            foreach ($global['extraHeaders'] as $k => $v) {
                $headers[(string) $k] = (string) $v;
            }
        }
        /** @var list<string> $cookies */
        $cookies = [];
        /** @var list<array{0: string, 1: string}> $formPairs */
        $formPairs = [];

        $params = is_array($cmd['params'] ?? null) ? $cmd['params'] : [];
        foreach ($params as $p) {
            if (!is_array($p)) {
                continue;
            }
            $flagName = (string) ($p['flagName'] ?? '');
            $wireName = (string) ($p['wireName'] ?? '');
            $location = (string) ($p['location'] ?? '');
            $valueType = (string) ($p['valueType'] ?? 'string');
            $required = ($p['required'] ?? false) === true;
            $isArray = ($p['isArray'] ?? false) === true;
            $delimiter = (string) ($p['delimiter'] ?? '');

            $vals = $flags[$flagName] ?? [];
            foreach ($vals as $v) {
                try {
                    self::validateTypedValue($flagName, $valueType, $v);
                } catch (\RuntimeException $e) {
                    fwrite(STDERR, 'error: ' . $e->getMessage() . "\n");
                    return 2;
                }
            }
            if ($required && $vals === []) {
                fwrite(STDERR, sprintf("error: missing required %s parameter %s\n", $location, $flagName));
                return 2;
            }
            if ($vals === []) {
                continue;
            }

            switch ($location) {
                case 'path':
                    $placeholder = '{' . $wireName . '}';
                    $resolvedPath = str_replace($placeholder, rawurlencode($vals[0]), $resolvedPath);
                    break;
                case 'query':
                    if ($isArray && $delimiter !== '') {
                        $queryPairs[] = [$wireName, implode($delimiter, $vals)];
                    } elseif ($isArray) {
                        foreach ($vals as $v) {
                            $queryPairs[] = [$wireName, $v];
                        }
                    } else {
                        $queryPairs[] = [$wireName, $vals[0]];
                    }
                    break;
                case 'header':
                    if ($isArray) {
                        $delim = $delimiter !== '' ? $delimiter : ',';
                        $headers[$wireName] = implode($delim, $vals);
                    } else {
                        $headers[$wireName] = $vals[0];
                    }
                    break;
                case 'cookie':
                    $cookies[] = $wireName . '=' . rawurlencode($vals[0]);
                    break;
                case 'form':
                    foreach ($vals as $v) {
                        $formPairs[] = [$wireName, $v];
                    }
                    break;
                default:
                    break;
            }
        }

        $bearerToken = (string) ($global['bearerToken'] ?? '');
        if ($bearerToken !== '' && !self::hasHeaderIgnoreCase($headers, 'Authorization')) {
            $headers['Authorization'] = 'Bearer ' . $bearerToken;
        }
        $basicAuth = (string) ($global['basicAuth'] ?? '');
        if ($basicAuth !== '' && !self::hasHeaderIgnoreCase($headers, 'Authorization')) {
            $headers['Authorization'] = 'Basic ' . base64_encode($basicAuth);
        }
        $apiKey = (string) ($global['apiKey'] ?? '');
        $apiKeyHeaderOverride = (string) ($global['apiKeyHeader'] ?? '');
        if ($apiKey !== '') {
            $schemes = is_array($cmd['apiKeySchemes'] ?? null) ? $cmd['apiKeySchemes'] : [];
            if ($schemes !== []) {
                foreach ($schemes as $scheme) {
                    if (!is_array($scheme)) {
                        continue;
                    }
                    $sName = (string) ($scheme['name'] ?? 'X-API-Key');
                    $sLoc = (string) ($scheme['location'] ?? 'header');
                    if ($sLoc === 'query') {
                        $queryPairs[] = [$sName, $apiKey];
                    } elseif ($sLoc === 'cookie') {
                        $cookies[] = $sName . '=' . rawurlencode($apiKey);
                    } else {
                        $hdr = $apiKeyHeaderOverride !== '' ? $apiKeyHeaderOverride : $sName;
                        $headers[$hdr] = $apiKey;
                    }
                }
            } else {
                $hdr = $apiKeyHeaderOverride !== '' ? $apiKeyHeaderOverride : 'X-API-Key';
                $headers[$hdr] = $apiKey;
            }
        }

        if ($cookies !== [] && !self::hasHeaderIgnoreCase($headers, 'Cookie')) {
            $headers['Cookie'] = implode('; ', $cookies);
        }

        try {
            [$loadedBody, $hasBody] = self::loadBodyBytes($parsed);
        } catch (\RuntimeException $e) {
            fwrite(STDERR, 'error: ' . $e->getMessage() . "\n");
            return 2;
        }

        $bodyKind = (string) ($cmd['bodyKind'] ?? '');
        $bodyContentType = (string) ($cmd['bodyContentType'] ?? '');
        $bodyRequired = ($cmd['bodyRequired'] ?? false) === true;
        $requestBody = null;

        switch ($bodyKind) {
            case 'json':
                if ($hasBody) {
                    try {
                        json_decode($loadedBody, false, 512, JSON_THROW_ON_ERROR);
                    } catch (\JsonException) {
                        fwrite(STDERR, "error: invalid --body-json payload: malformed JSON\n");
                        return 2;
                    }
                    $ct = $bodyContentType !== '' ? $bodyContentType : 'application/json';
                    if (!self::hasHeaderIgnoreCase($headers, 'Content-Type')) {
                        $headers['Content-Type'] = $ct;
                    }
                    $requestBody = $loadedBody;
                } elseif ($bodyRequired) {
                    fwrite(STDERR, "error: missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)\n");
                    return 2;
                }
                break;
            case 'text':
            case 'binary':
                if ($hasBody) {
                    $ct = $bodyContentType !== '' ? $bodyContentType : 'application/octet-stream';
                    if (!self::hasHeaderIgnoreCase($headers, 'Content-Type')) {
                        $headers['Content-Type'] = $ct;
                    }
                    $requestBody = $loadedBody;
                } elseif ($bodyRequired) {
                    fwrite(STDERR, "error: missing required request body (pass --body-json or --body-file)\n");
                    return 2;
                }
                break;
            case 'form':
            case 'multipart':
                if ($hasBody) {
                    $ct = $bodyContentType !== '' ? $bodyContentType : 'application/x-www-form-urlencoded';
                    if (!self::hasHeaderIgnoreCase($headers, 'Content-Type')) {
                        $headers['Content-Type'] = $ct;
                    }
                    $requestBody = $loadedBody;
                } elseif ($formPairs !== []) {
                    if (!self::hasHeaderIgnoreCase($headers, 'Content-Type')) {
                        $headers['Content-Type'] = 'application/x-www-form-urlencoded';
                    }
                    $encodedForm = [];
                    foreach ($formPairs as [$fk, $fv]) {
                        $encodedForm[] = rawurlencode($fk) . '=' . rawurlencode($fv);
                    }
                    $requestBody = implode('&', $encodedForm);
                } elseif ($bodyRequired) {
                    fwrite(STDERR, "error: missing required form body\n");
                    return 2;
                }
                break;
            default:
                if ($hasBody) {
                    if (!self::hasHeaderIgnoreCase($headers, 'Content-Type')) {
                        $headers['Content-Type'] = 'application/json';
                    }
                    $requestBody = $loadedBody;
                }
                break;
        }

        if (!str_starts_with($resolvedPath, '/')) {
            $resolvedPath = '/' . $resolvedPath;
        }
        $baseUrl = rtrim((string) ($global['baseUrl'] ?? 'http://127.0.0.1:8080'), '/');
        $targetUrl = $baseUrl . $resolvedPath;
        if ($queryPairs !== []) {
            $qsParts = [];
            foreach ($queryPairs as [$qk, $qv]) {
                $qsParts[] = rawurlencode($qk) . '=' . rawurlencode($qv);
            }
            $targetUrl .= '?' . implode('&', $qsParts);
        }

        if (!self::hasHeaderIgnoreCase($headers, 'Accept')) {
            $headers['Accept'] = 'application/json, */*;q=0.8';
        }
        if (!self::hasHeaderIgnoreCase($headers, 'User-Agent')) {
            $headers['User-Agent'] = 'openapi-generator-rs-php-cli/0.2.0';
        }
        if (!self::hasHeaderIgnoreCase($headers, 'Connection')) {
            $headers['Connection'] = 'close';
        }

        $headerLines = [];
        foreach ($headers as $k => $v) {
            $cleanK = str_replace(["\r", "\n"], '', $k);
            $cleanV = str_replace(["\r", "\n"], '', $v);
            $headerLines[] = $cleanK . ': ' . $cleanV;
        }

        $method = strtoupper((string) ($cmd['method'] ?? 'GET'));
        $timeoutMs = (int) ($global['timeoutMs'] ?? 30000);
        $httpOptions = [
            'method' => $method,
            'header' => implode("\r\n", $headerLines),
            'ignore_errors' => true,
            'protocol_version' => 1.1,
            'timeout' => max(1.0, ((float) $timeoutMs) / 1000.0),
        ];
        if ($requestBody !== null) {
            $httpOptions['content'] = $requestBody;
        }

        $context = stream_context_create(['http' => $httpOptions]);
        $http_response_header = [];
        $rawResp = @file_get_contents($targetUrl, false, $context);
        $respHeaders = function_exists('http_get_last_response_headers')
            ? (http_get_last_response_headers() ?? [])
            : $http_response_header;

        $statusCode = 0;
        $statusText = '';
        if (is_array($respHeaders)) {
            foreach ($respHeaders as $line) {
                if (is_string($line) && preg_match('/^HTTP\/\d(?:\.\d)?\s+(\d{3})(?:\s+(.*))?$/i', $line, $m) === 1) {
                    $statusCode = (int) $m[1];
                    $statusText = isset($m[2]) ? trim($m[2]) : '';
                }
            }
        }

        if ($rawResp === false && $statusCode === 0) {
            $err = error_get_last();
            $msg = is_array($err) && isset($err['message']) ? (string) $err['message'] : 'connection failed';
            fwrite(STDERR, 'error: HTTP request failed: ' . $msg . "\n");
            return 1;
        }

        $bodyStr = is_string($rawResp) ? $rawResp : '';
        $formatted = self::formatBody($bodyStr);

        if ($statusCode >= 400) {
            $statusLine = sprintf('HTTP %d%s', $statusCode, $statusText !== '' ? ' ' . $statusText : '');
            if ($formatted !== '') {
                fwrite(STDERR, $statusLine . "\n" . $formatted . "\n");
            } else {
                fwrite(STDERR, $statusLine . "\n");
            }
            return 1;
        }

        if ($formatted !== '') {
            fwrite(STDOUT, $formatted . "\n");
        }
        return 0;
    }
}
