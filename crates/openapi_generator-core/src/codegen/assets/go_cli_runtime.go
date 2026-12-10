package cli

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"sort"
	"strconv"
	"strings"
	"time"
)

// ParamSpec describes a typed CLI flag bound to an OpenAPI operation parameter or form field.
type ParamSpec struct {
	WireName  string
	FlagName  string
	Location  string // "path", "query", "header", "cookie", "form"
	ValueType string // "string", "integer", "number", "boolean"
	Required  bool
	IsArray   bool
	Delimiter string
}

// APIKeyScheme describes an OpenAPI apiKey security scheme attached to an operation.
type APIKeyScheme struct {
	Name     string
	Location string // "header", "query", "cookie"
}

// CommandSpec describes one generated OpenAPI CLI subcommand.
type CommandSpec struct {
	Name            string
	Aliases         []string
	Method          string
	Path            string
	Summary         string
	Params          []ParamSpec
	BodyKind        string // "", "json", "text", "binary", "form", "multipart"
	BodyContentType string
	BodyRequired    bool
	APIKeySchemes   []APIKeyScheme
}

// GlobalOptions holds global CLI connection and authentication flags.
type GlobalOptions struct {
	BaseURL      string
	BearerToken  string
	BasicAuth    string
	APIKey       string
	APIKeyHeader string
	ExtraHeaders map[string]string
	TimeoutMs    int64
}

type parsedArgs struct {
	global     GlobalOptions
	subcommand string
	help       bool
	flags      map[string][]string
	bodyJSON   string
	hasBodyJS  bool
	bodyFile   string
	hasBodyFl  bool
}

func defaultGlobalOptions(defaultBaseURL string) GlobalOptions {
	base := strings.TrimRight(strings.TrimSpace(os.Getenv("OPENAPI_BASE_URL")), "/")
	if base == "" {
		base = strings.TrimRight(strings.TrimSpace(defaultBaseURL), "/")
	}
	if base == "" {
		base = "http://127.0.0.1:8080"
	}
	return GlobalOptions{
		BaseURL:      base,
		BearerToken:  os.Getenv("OPENAPI_BEARER_TOKEN"),
		BasicAuth:    os.Getenv("OPENAPI_BASIC_AUTH"),
		APIKey:       os.Getenv("OPENAPI_API_KEY"),
		APIKeyHeader: os.Getenv("OPENAPI_API_KEY_HEADER"),
		ExtraHeaders: map[string]string{},
		TimeoutMs:    30000,
	}
}

func parseArgs(args []string, defaultBaseURL string) (parsedArgs, error) {
	out := parsedArgs{
		global: defaultGlobalOptions(defaultBaseURL),
		flags:  map[string][]string{},
	}

	nextVal := func(i *int, hasInline bool, inlineVal string, flagName string) (string, error) {
		if hasInline {
			return inlineVal, nil
		}
		if *i+1 < len(args) {
			*i = *i + 1
			return args[*i], nil
		}
		return "", fmt.Errorf("missing value for %s", flagName)
	}

	for i := 0; i < len(args); i++ {
		arg := args[i]
		if arg == "-h" || arg == "--help" {
			out.help = true
			continue
		}
		if !strings.HasPrefix(arg, "-") {
			if out.subcommand == "" {
				out.subcommand = arg
				continue
			}
			return out, fmt.Errorf("unexpected positional argument %q", arg)
		}

		flagName := arg
		hasInline := false
		inlineVal := ""
		if idx := strings.IndexByte(arg, '='); idx >= 0 {
			flagName = arg[:idx]
			inlineVal = arg[idx+1:]
			hasInline = true
		}

		switch flagName {
		case "--base-url":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.global.BaseURL = strings.TrimRight(strings.TrimSpace(v), "/")
		case "--bearer-token":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.global.BearerToken = v
		case "--basic-auth":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.global.BasicAuth = v
		case "--api-key":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.global.APIKey = v
		case "--api-key-header":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.global.APIKeyHeader = v
		case "--header":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			colon := strings.IndexByte(v, ':')
			if colon <= 0 {
				return out, fmt.Errorf("invalid --header %q: expected Name: Value", v)
			}
			k := strings.TrimSpace(v[:colon])
			val := strings.TrimSpace(v[colon+1:])
			out.global.ExtraHeaders[k] = val
		case "--timeout-ms":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			ms, err := strconv.ParseInt(v, 10, 64)
			if err != nil || ms <= 0 {
				return out, fmt.Errorf("invalid --timeout-ms %q", v)
			}
			out.global.TimeoutMs = ms
		case "--body-json":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.bodyJSON = v
			out.hasBodyJS = true
		case "--body-file":
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.bodyFile = v
			out.hasBodyFl = true
		default:
			v, err := nextVal(&i, hasInline, inlineVal, flagName)
			if err != nil {
				return out, err
			}
			out.flags[flagName] = append(out.flags[flagName], v)
		}
	}

	return out, nil
}

func validateTypedValue(flagName string, valueType string, raw string) error {
	switch valueType {
	case "integer":
		if _, err := strconv.ParseInt(raw, 10, 64); err != nil {
			return fmt.Errorf("invalid integer value %q for %s", raw, flagName)
		}
	case "number":
		if _, err := strconv.ParseFloat(raw, 64); err != nil {
			return fmt.Errorf("invalid number value %q for %s", raw, flagName)
		}
	case "boolean":
		if _, err := strconv.ParseBool(raw); err != nil {
			return fmt.Errorf("invalid boolean value %q for %s", raw, flagName)
		}
	}
	return nil
}

func loadBodyBytes(p parsedArgs) ([]byte, bool, error) {
	if p.hasBodyJS {
		if p.bodyJSON == "-" {
			raw, err := io.ReadAll(os.Stdin)
			if err != nil {
				return nil, false, fmt.Errorf("failed to read stdin for --body-json -: %w", err)
			}
			return raw, true, nil
		}
		return []byte(p.bodyJSON), true, nil
	}
	if p.hasBodyFl {
		raw, err := os.ReadFile(p.bodyFile)
		if err != nil {
			return nil, false, fmt.Errorf("failed to read --body-file %q: %w", p.bodyFile, err)
		}
		return raw, true, nil
	}
	return nil, false, nil
}

func printCommandHelp(cmd CommandSpec) {
	fmt.Printf("Subcommand: %s (%s %s)\n", cmd.Name, cmd.Method, cmd.Path)
	if cmd.Summary != "" {
		fmt.Printf("  %s\n", cmd.Summary)
	}
	if len(cmd.Params) > 0 {
		fmt.Println("\nParameters:")
		for _, p := range cmd.Params {
			req := "optional"
			if p.Required {
				req = "required"
			}
			fmt.Printf("  %s <%s> (%s, %s: %s)\n", p.FlagName, p.ValueType, req, p.Location, p.WireName)
		}
	}
	if cmd.BodyKind != "" {
		req := "optional"
		if cmd.BodyRequired {
			req = "required"
		}
		fmt.Printf("\nRequest Body:\n  --body-json <JSON|-> / --body-file <PATH> (%s, %s)\n", req, cmd.BodyKind)
	}
}

func printRootHelp(binName, title, version, defaultBaseURL string, cmds []CommandSpec) {
	fmt.Printf("%s (%s) — Go CLI Client\n\n", title, version)
	fmt.Printf("USAGE:\n  %s <SUBCOMMAND> [FLAGS]\n\n", binName)
	fmt.Println("GLOBAL FLAGS:")
	fmt.Printf("  --base-url <URL>          Target API base URL (default: %s, env: OPENAPI_BASE_URL)\n", defaultBaseURL)
	fmt.Println("  --bearer-token <TOKEN>    Bearer auth token (env: OPENAPI_BEARER_TOKEN)")
	fmt.Println("  --api-key <KEY>           API key value (env: OPENAPI_API_KEY)")
	fmt.Println("  --api-key-header <NAME>   Override API key header name (default: X-API-Key)")
	fmt.Println("  --basic-auth <USER:PASS>  HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)")
	fmt.Println("  --header <Name: Value>    Extra HTTP header (repeatable)")
	fmt.Println("  --timeout-ms <MS>         HTTP request timeout in milliseconds (default: 30000)")
	fmt.Println("  -h, --help                Print help information")
	fmt.Println("\nBUILT-IN COMMANDS:")
	fmt.Println("  list-commands             List all available subcommands")
	fmt.Println("  version                   Print API version")
	fmt.Printf("\nOPERATIONS (%d):\n", len(cmds))
	for _, c := range cmds {
		fmt.Printf("  %-32s %s %s\n", c.Name, c.Method, c.Path)
	}
}

func hasHeaderIgnoreCase(h http.Header, name string) bool {
	return h.Get(name) != ""
}

func executeCommand(cmd CommandSpec, parsed parsedArgs) int {
	if parsed.help {
		printCommandHelp(cmd)
		return 0
	}

	resolvedPath := cmd.Path
	query := url.Values{}
	headers := http.Header{}
	for k, v := range parsed.global.ExtraHeaders {
		headers.Set(k, v)
	}
	var cookies []string
	formVals := url.Values{}

	for _, p := range cmd.Params {
		vals := parsed.flags[p.FlagName]
		for _, v := range vals {
			if err := validateTypedValue(p.FlagName, p.ValueType, v); err != nil {
				fmt.Fprintf(os.Stderr, "error: %v\n", err)
				return 2
			}
		}
		if p.Required && len(vals) == 0 {
			fmt.Fprintf(os.Stderr, "error: missing required %s parameter %s\n", p.Location, p.FlagName)
			return 2
		}
		if len(vals) == 0 {
			continue
		}
		switch p.Location {
		case "path":
			placeholder := "{" + p.WireName + "}"
			resolvedPath = strings.ReplaceAll(resolvedPath, placeholder, url.PathEscape(vals[0]))
		case "query":
			if p.IsArray && p.Delimiter != "" {
				query.Add(p.WireName, strings.Join(vals, p.Delimiter))
			} else if p.IsArray {
				for _, v := range vals {
					query.Add(p.WireName, v)
				}
			} else {
				query.Add(p.WireName, vals[0])
			}
		case "header":
			if p.IsArray {
				delim := p.Delimiter
				if delim == "" {
					delim = ","
				}
				headers.Set(p.WireName, strings.Join(vals, delim))
			} else {
				headers.Set(p.WireName, vals[0])
			}
		case "cookie":
			cookies = append(cookies, fmt.Sprintf("%s=%s", p.WireName, url.QueryEscape(vals[0])))
		case "form":
			for _, v := range vals {
				formVals.Add(p.WireName, v)
			}
		}
	}

	if parsed.global.BearerToken != "" && !hasHeaderIgnoreCase(headers, "Authorization") {
		headers.Set("Authorization", "Bearer "+parsed.global.BearerToken)
	}
	if parsed.global.BasicAuth != "" && !hasHeaderIgnoreCase(headers, "Authorization") {
		encoded := base64.StdEncoding.EncodeToString([]byte(parsed.global.BasicAuth))
		headers.Set("Authorization", "Basic "+encoded)
	}
	if parsed.global.APIKey != "" {
		if len(cmd.APIKeySchemes) > 0 {
			for _, scheme := range cmd.APIKeySchemes {
				switch scheme.Location {
				case "query":
					query.Add(scheme.Name, parsed.global.APIKey)
				case "cookie":
					cookies = append(cookies, fmt.Sprintf("%s=%s", scheme.Name, url.QueryEscape(parsed.global.APIKey)))
				default:
					hdr := scheme.Name
					if parsed.global.APIKeyHeader != "" {
						hdr = parsed.global.APIKeyHeader
					}
					headers.Set(hdr, parsed.global.APIKey)
				}
			}
		} else {
			hdr := parsed.global.APIKeyHeader
			if hdr == "" {
				hdr = "X-API-Key"
			}
			headers.Set(hdr, parsed.global.APIKey)
		}
	}

	if len(cookies) > 0 {
		headers.Set("Cookie", strings.Join(cookies, "; "))
	}

	loadedBody, hasBody, err := loadBodyBytes(parsed)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: %v\n", err)
		return 2
	}

	var bodyReader io.Reader
	switch cmd.BodyKind {
	case "json":
		if hasBody {
			if !json.Valid(loadedBody) {
				fmt.Fprintf(os.Stderr, "error: invalid --body-json payload: malformed JSON\n")
				return 2
			}
			ct := cmd.BodyContentType
			if ct == "" {
				ct = "application/json"
			}
			if !hasHeaderIgnoreCase(headers, "Content-Type") {
				headers.Set("Content-Type", ct)
			}
			bodyReader = bytes.NewReader(loadedBody)
		} else if cmd.BodyRequired {
			fmt.Fprintf(os.Stderr, "error: missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)\n")
			return 2
		}
	case "text", "binary":
		if hasBody {
			ct := cmd.BodyContentType
			if ct == "" {
				ct = "application/octet-stream"
			}
			if !hasHeaderIgnoreCase(headers, "Content-Type") {
				headers.Set("Content-Type", ct)
			}
			bodyReader = bytes.NewReader(loadedBody)
		} else if cmd.BodyRequired {
			fmt.Fprintf(os.Stderr, "error: missing required request body (pass --body-json or --body-file)\n")
			return 2
		}
	case "form", "multipart":
		if hasBody {
			ct := cmd.BodyContentType
			if ct == "" {
				ct = "application/x-www-form-urlencoded"
			}
			if !hasHeaderIgnoreCase(headers, "Content-Type") {
				headers.Set("Content-Type", ct)
			}
			bodyReader = bytes.NewReader(loadedBody)
		} else if len(formVals) > 0 {
			if !hasHeaderIgnoreCase(headers, "Content-Type") {
				headers.Set("Content-Type", "application/x-www-form-urlencoded")
			}
			bodyReader = strings.NewReader(formVals.Encode())
		} else if cmd.BodyRequired {
			fmt.Fprintf(os.Stderr, "error: missing required form body\n")
			return 2
		}
	default:
		if hasBody {
			if !hasHeaderIgnoreCase(headers, "Content-Type") {
				headers.Set("Content-Type", "application/json")
			}
			bodyReader = bytes.NewReader(loadedBody)
		}
	}

	if !strings.HasPrefix(resolvedPath, "/") {
		resolvedPath = "/" + resolvedPath
	}
	targetURL := parsed.global.BaseURL + resolvedPath
	if len(query) > 0 {
		targetURL += "?" + query.Encode()
	}

	req, err := http.NewRequest(cmd.Method, targetURL, bodyReader)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: failed to construct HTTP request: %v\n", err)
		return 1
	}
	for k, vals := range headers {
		for _, v := range vals {
			req.Header.Add(k, v)
		}
	}
	if req.Header.Get("Accept") == "" {
		req.Header.Set("Accept", "application/json, */*;q=0.8")
	}
	if req.Header.Get("User-Agent") == "" {
		req.Header.Set("User-Agent", "openapi-generator-rs-go-cli/0.2.0")
	}

	client := &http.Client{
		Timeout: time.Duration(parsed.global.TimeoutMs) * time.Millisecond,
	}
	resp, err := client.Do(req)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: HTTP request failed: %v\n", err)
		return 1
	}
	defer resp.Body.Close()

	respBody, err := io.ReadAll(resp.Body)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: failed to read HTTP response body: %v\n", err)
		return 1
	}

	formatted := formatBody(respBody)
	if resp.StatusCode >= 400 {
		if formatted != "" {
			fmt.Fprintf(os.Stderr, "HTTP %d %s\n%s\n", resp.StatusCode, resp.Status, formatted)
		} else {
			fmt.Fprintf(os.Stderr, "HTTP %d %s\n", resp.StatusCode, resp.Status)
		}
		return 1
	}

	if formatted != "" {
		fmt.Println(formatted)
	}
	return 0
}

func formatBody(raw []byte) string {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		return ""
	}
	if json.Valid(trimmed) {
		var pretty bytes.Buffer
		if err := json.Indent(&pretty, trimmed, "", "  "); err == nil {
			return pretty.String()
		}
	}
	return string(trimmed)
}

func runDispatcher(binName, title, version, defaultBaseURL string, cmds []CommandSpec, args []string) int {
	parsed, err := parseArgs(args, defaultBaseURL)
	if err != nil {
		fmt.Fprintf(os.Stderr, "error: %v\n", err)
		return 2
	}

	if parsed.subcommand == "" || parsed.subcommand == "help" {
		printRootHelp(binName, title, version, defaultBaseURL, cmds)
		return 0
	}
	if parsed.subcommand == "version" {
		fmt.Printf("%s %s\n", title, version)
		return 0
	}
	if parsed.subcommand == "list-commands" {
		names := make([]string, 0, len(cmds))
		for _, c := range cmds {
			names = append(names, c.Name)
		}
		sort.Strings(names)
		for _, n := range names {
			fmt.Println(n)
		}
		return 0
	}

	for _, c := range cmds {
		if c.Name == parsed.subcommand {
			return executeCommand(c, parsed)
		}
		for _, alias := range c.Aliases {
			if alias == parsed.subcommand {
				return executeCommand(c, parsed)
			}
		}
	}

	fmt.Fprintf(os.Stderr, "error: unknown subcommand %q (run `%s --help` for usage)\n", parsed.subcommand, binName)
	return 2
}
