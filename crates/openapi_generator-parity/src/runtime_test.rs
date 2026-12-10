//! Live local mock HTTP server + end-to-end runtime execution parity tests for all 5 generated
//! SDK targets: `typescript-fetch`, `typescript-axios`, `python`, `go`, and `rust`.
//!
//! Uses pure Rust `std::net::TcpListener` on `127.0.0.1:0` (zero external network traffic).

use openapi_generator_core::{
    build_ir, generate_ir, load_spec_from_path, GeneratorOptions, LoadOptions, MockEngine,
    MockServerHandle, Target,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeTestResult {
    pub suite: String,
    pub target: String,
    pub passed: bool,
    pub requests_verified: usize,
    pub elapsed_ms: f64,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

struct MockServer {
    port: u16,
    recorded: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start() -> Result<Self, String> {
        let listener =
            TcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind mock server: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;

        let recorded: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let rec_clone = Arc::clone(&recorded);
        let stop_clone = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        handle_connection(stream, &rec_clone);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            port,
            recorded,
            stop,
            handle: Some(handle),
        })
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn take_recorded(&self) -> Vec<RecordedRequest> {
        let mut guard = self.recorded.lock().unwrap_or_else(|e| e.into_inner());
        let out = guard.clone();
        guard.clear();
        out
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, recorded: &Arc<Mutex<Vec<RecordedRequest>>>) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_target = parts[1];
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(&mut reader)
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        let mut buf = vec![0u8; len];
        let _ = reader.read_exact(&mut buf);
        String::from_utf8_lossy(&buf).to_string()
    } else {
        String::new()
    };

    let req = RecordedRequest {
        method,
        path,
        query,
        headers,
        body,
    };
    let (status, reason, content_type, resp_body) = route_mock_request(&req);
    {
        let mut guard = recorded.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(req);
    }

    let resp_bytes = resp_body.as_bytes();
    let header_block = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp_bytes.len()
    );
    let _ = stream.write_all(header_block.as_bytes());
    let _ = stream.write_all(resp_bytes);
    let _ = stream.flush();
}

fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> String {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).unwrap_or(0) == 0 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("0");
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let mut chunk = vec![0u8; size];
        if reader.read_exact(&mut chunk).is_err() {
            break;
        }
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    String::from_utf8_lossy(&out).to_string()
}

fn route_mock_request(req: &RecordedRequest) -> (u16, &'static str, &'static str, String) {
    match (req.method.as_str(), req.path.as_str()) {
        // ---- 01_petstore_crud ----
        ("GET", "/pets") => {
            let body = json!([
                {
                    "id": 1,
                    "name": "Rex",
                    "category": { "id": 10, "name": "Dogs" },
                    "photoUrls": ["https://img.example.com/rex.jpg"],
                    "tags": [{ "id": 1, "name": "friendly" }],
                    "status": "available",
                    "birthDate": "2023-05-14",
                    "weightKg": 18.5
                }
            ]);
            (200, "OK", "application/json", body.to_string())
        }
        ("POST", "/pets") => {
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let name = parsed["name"].as_str().unwrap_or("Unnamed");
            let status = parsed["status"].as_str().unwrap_or("available");
            let photo_urls = parsed
                .get("photoUrls")
                .cloned()
                .unwrap_or_else(|| json!(["https://img.example.com/new.jpg"]));
            let body = json!({
                "id": 42,
                "name": name,
                "category": parsed.get("category").cloned().unwrap_or_else(|| json!({"id": 2, "name": "Cats"})),
                "photoUrls": photo_urls,
                "tags": parsed.get("tags").cloned().unwrap_or_else(|| json!([])),
                "status": status,
                "birthDate": "2024-02-01",
                "weightKg": 4.25
            });
            (201, "Created", "application/json", body.to_string())
        }
        ("GET", "/pets/42") => {
            let body = json!({
                "id": 42,
                "name": "Mochi",
                "photoUrls": ["https://img.example.com/mochi.jpg"],
                "status": "available",
                "birthDate": "2024-02-01",
                "weightKg": 4.25
            });
            (200, "OK", "application/json", body.to_string())
        }
        ("GET", "/pets/999") => (
            404,
            "Not Found",
            "application/json",
            json!({"error": "pet_not_found", "message": "Pet 999 does not exist"}).to_string(),
        ),
        ("POST", "/store/orders") => {
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let ship_date = parsed["shipDate"]
                .as_str()
                .unwrap_or("2026-06-15T10:30:00.000Z");
            let body = json!({
                "id": 77,
                "petId": parsed["petId"].as_i64().unwrap_or(42),
                "quantity": parsed["quantity"].as_i64().unwrap_or(1),
                "shipDate": ship_date,
                "status": "placed",
                "complete": true
            });
            (200, "OK", "application/json", body.to_string())
        }

        // ---- 02_billing_invoicing ----
        ("GET", "/invoices") => {
            let body = json!({
                "data": [sample_invoice("inv-001", "open")],
                "pageInfo": {
                    "nextCursor": "cur_page_2",
                    "hasMore": true,
                    "totalCount": 12
                }
            });
            (200, "OK", "application/json", body.to_string())
        }
        ("POST", "/invoices") => {
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            if parsed["memo"].as_str() == Some("TRIGGER_422") {
                return (
                    422,
                    "Unprocessable Entity",
                    "application/json",
                    json!({
                        "code": "VALIDATION_ERROR",
                        "message": "Invalid invoice draft"
                    })
                    .to_string(),
                );
            }
            (
                201,
                "Created",
                "application/json",
                sample_invoice("inv-new-002", "draft").to_string(),
            )
        }
        ("POST", p) if p.starts_with("/invoices/") && p.ends_with("/finalize") => {
            if !req.headers.contains_key("idempotency-key") {
                return (
                    422,
                    "Unprocessable Entity",
                    "application/json",
                    json!({"error": "missing_idempotency_key"}).to_string(),
                );
            }
            (
                200,
                "OK",
                "application/json",
                sample_invoice("inv-new-002", "open").to_string(),
            )
        }

        // ---- 09_security_schemes ----
        ("GET", "/secrets") => {
            if req.headers.get("authorization").map(String::as_str)
                != Some("Bearer jwt-secret-token")
            {
                return (
                    401,
                    "Unauthorized",
                    "application/json",
                    json!({"error": "missing_bearer"}).to_string(),
                );
            }
            let body = json!([
                {
                    "key": "db_password",
                    "version": 3,
                    "rotatedAt": "2026-01-10T12:00:00.000Z"
                }
            ]);
            (200, "OK", "application/json", body.to_string())
        }
        ("POST", "/secrets") => {
            let has_bearer = req.headers.get("authorization").map(String::as_str)
                == Some("Bearer jwt-secret-token");
            let has_key = req.headers.get("x-api-key").map(String::as_str) == Some("hdr-key-999");
            if !has_bearer || !has_key {
                return (
                    401,
                    "Unauthorized",
                    "application/json",
                    json!({"error": "missing_auth"}).to_string(),
                );
            }
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            let body = json!({
                "key": parsed["key"].as_str().unwrap_or("k"),
                "version": 1,
                "rotatedAt": "2026-03-01T09:15:30.000Z"
            });
            (201, "Created", "application/json", body.to_string())
        }
        ("GET", p) if p.starts_with("/secrets/") => {
            if !req.query.contains("api_key=qry-key-777") {
                return (
                    401,
                    "Unauthorized",
                    "application/json",
                    json!({"error": "missing_query_api_key"}).to_string(),
                );
            }
            let key = p.trim_start_matches("/secrets/");
            let body = json!({
                "key": key,
                "version": 5,
                "rotatedAt": "2026-03-02T14:00:00.000Z"
            });
            (200, "OK", "application/json", body.to_string())
        }
        ("POST", "/auth/token") => {
            // Basic base64("alice:s3cr3t") == "YWxpY2U6czNjcjN0"
            if req.headers.get("authorization").map(String::as_str)
                != Some("Basic YWxpY2U6czNjcjN0")
            {
                return (
                    401,
                    "Unauthorized",
                    "application/json",
                    json!({"error": "bad_basic_auth"}).to_string(),
                );
            }
            let body = json!({
                "access_token": "tok_live_abc123",
                "token_type": "Bearer",
                "expires_in": 3600,
                "refresh_token": "ref_live_xyz789"
            });
            (200, "OK", "application/json", body.to_string())
        }
        ("GET", "/health") => (200, "OK", "text/plain", "healthy".to_string()),

        // ---- 20_formats_and_edge_cases (Decimal + 422 typed ValidationError) ----
        ("POST", "/transfers") => {
            let parsed: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
            if parsed["amount"].as_str() == Some("-1.00") {
                return (
                    422,
                    "Unprocessable Entity",
                    "application/json",
                    json!({
                        "code": "NEGATIVE_AMOUNT",
                        "message": "Transfer amount must be positive",
                        "issues": [
                            { "field": "amount", "reason": "must be > 0" }
                        ]
                    })
                    .to_string(),
                );
            }
            let body = json!({
                "id": "550e8400-e29b-41d4-a716-446655440000",
                "amount": parsed["amount"].as_str().unwrap_or("1234.5678"),
                "fee": "0.25",
                "valueDate": parsed["valueDate"].as_str().unwrap_or("2026-05-01"),
                "createdAt": "2026-05-01T11:22:33.000Z",
                "settledAt": null,
                "tags": ["sepa", "instant"],
                "auditMap": {
                    "init": { "actor": "system", "at": "2026-05-01T11:22:33.000Z" }
                }
            });
            (201, "Created", "application/json", body.to_string())
        }

        _ => (
            404,
            "Not Found",
            "application/json",
            json!({"error": "unhandled_route", "method": req.method, "path": req.path}).to_string(),
        ),
    }
}

fn sample_invoice(id: &str, status: &str) -> Value {
    json!({
        "id": id,
        "number": "INV-2026-0042",
        "status": status,
        "customer": {
            "id": "11111111-2222-3333-4444-555555555555",
            "name": "Acme Industrial",
            "email": "billing@acme.example",
            "billingAddress": {
                "line1": "42 Rue de la Paix",
                "city": "Paris",
                "postalCode": "75002",
                "country": "FR"
            },
            "createdAt": "2025-11-01T08:15:00.000Z"
        },
        "lineItems": [
            {
                "id": "li-1",
                "description": "Cloud Platform Seat",
                "quantity": 3,
                "unitPrice": { "amountMinor": 4900, "currency": "EUR" },
                "amount": { "amountMinor": 14700, "currency": "EUR" }
            }
        ],
        "subtotal": { "amountMinor": 14700, "currency": "EUR" },
        "taxTotal": { "amountMinor": 2940, "currency": "EUR" },
        "total": { "amountMinor": 17640, "currency": "EUR" },
        "issuedAt": "2026-04-01T09:00:00.000Z",
        "dueDate": "2026-05-01"
    })
}

fn write_sdk_files(dir: &Path, files: &BTreeMap<String, String>) -> Result<(), String> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for (rel, content) in files {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&p, content).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn compile_ts_to_cjs(src_dir: &Path, out_dir: &Path, tsc_bin: &Path) -> Result<(), String> {
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let abs_out = fs::canonicalize(out_dir).map_err(|e| e.to_string())?;
    let tsconfig = json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "CommonJS",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "esModuleInterop": true,
            "skipLibCheck": true,
            "outDir": abs_out.to_string_lossy()
        },
        "include": ["**/*.ts"]
    });
    let cfg_path = src_dir.join("tsconfig.runtime.json");
    fs::write(
        &cfg_path,
        serde_json::to_string_pretty(&tsconfig).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let out = Command::new(tsc_bin)
        .arg("-p")
        .arg(&cfg_path)
        .output()
        .map_err(|e| format!("failed to run tsc for runtime test: {e}"))?;
    if !out.status.success() {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return Err(format!("tsc compile failed: {}", combined.trim()));
    }
    Ok(())
}

fn generate_fixture_sdk(
    fixture_rel: &str,
    target: Target,
    opts: &GeneratorOptions,
    dir: &Path,
) -> Result<(), String> {
    let path = PathBuf::from("parity").join(fixture_rel);
    let doc = load_spec_from_path(&path, &LoadOptions::default()).map_err(|e| e.to_string())?;
    let ir = build_ir(&doc).map_err(|e| e.to_string())?;
    let sdk = generate_ir(&ir, target, opts).map_err(|e| e.to_string())?;
    write_sdk_files(dir, &sdk.files)
}

/// Run the full end-to-end live mock HTTP/MCP runtime execution suite across all generated
/// client & server targets (`typescript-fetch`, `typescript-axios`, `python` + `python-httpx`,
/// `go`, `rust`, `rust-axum`, `mock`, `go-server`, `java-server`, `typescript-node-server`,
/// `php-server`, `typescript-mcp-server`, `java-httpclient`, `python-stdlib-server`, and `rust-cli`).
pub fn run_runtime_contract_suite(
    tsc_bin: Option<&Path>,
    local_go: bool,
    docker_go_img: Option<&str>,
    local_javac: bool,
    docker_java_img: Option<&str>,
    local_php: bool,
    docker_php_img: Option<&str>,
) -> Vec<RuntimeTestResult> {
    let mut results = Vec::new();
    let server = match MockServer::start() {
        Ok(s) => s,
        Err(e) => {
            results.push(RuntimeTestResult {
                suite: "mock-server".to_string(),
                target: "all".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: 0.0,
                detail: e,
            });
            return results;
        }
    };

    let tmp_root = PathBuf::from("parity/tmp/runtime");
    let _ = fs::remove_dir_all(&tmp_root);
    let _ = fs::create_dir_all(&tmp_root);

    // 1 & 2. TypeScript-fetch + TypeScript-axios live execution via Node
    if let Some(tsc) = tsc_bin {
        results.push(run_ts_fetch_live(&server, &tmp_root, tsc));
        results.push(run_ts_axios_live(&server, &tmp_root, tsc));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-fetch".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for runtime JS compilation".to_string(),
        });
    }

    // 3. Python live execution via python3
    results.push(run_python_live(&server, &tmp_root));

    // 4. Go live execution via local `go test` or Docker `golang` with `--network host`
    results.push(run_go_live(&server, &tmp_root, local_go, docker_go_img));

    // 5. Rust live execution via offline `cargo test` with real TCP HTTP/1.1 transport
    results.push(run_rust_live(&server, &tmp_root));

    // 6. Generated `rust-axum` server <-> generated `typescript-fetch` & `python` clients live wire interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_rust_axum_client_server_interop_live(&tmp_root, tsc));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-server<->clients".to_string(),
            target: "rust-axum<->ts+py".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for client<->server interop test".to_string(),
        });
    }

    // 7. Built-in `openapi-generator-rs mock` server on Petstore + Billing <-> generated
    //    `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs!
    if let Some(tsc) = tsc_bin {
        results.push(run_builtin_mock_sdk_roundtrip_live(&tmp_root, tsc));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore+billing-auto-mock".to_string(),
            target: "mock<->ts+py+rs".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for mock<->SDK live roundtrip test".to_string(),
        });
    }

    // 8. Generated `go-server` (Go 1.22+ net/http ServeMux) <-> generated `typescript-fetch` &
    //    `python` clients live wire interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_go_server_client_server_interop_live(
            &tmp_root,
            tsc,
            local_go,
            docker_go_img,
        ));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-go-server<->clients".to_string(),
            target: "go-server<->ts+py".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for go-server client<->server interop test".to_string(),
        });
    }

    // 9. Generated `java-server` (JDK 21 HttpServer + virtual threads) <-> generated
    //    `typescript-fetch`, `python-httpx` (async), and `go` clients live wire interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_java_server_client_server_interop_live(
            &tmp_root,
            tsc,
            local_go,
            docker_go_img,
            local_javac,
            docker_java_img,
        ));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-java-server<->clients".to_string(),
            target: "java-server<->ts+py-httpx+go".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for java-server client<->server interop test".to_string(),
        });
    }

    // 10. Generated `typescript-node-server` (zero-dependency Node `node:http`) <-> generated
    //     `python-httpx` (async), `go`, and `rust` clients live wire interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_ts_node_server_client_server_interop_live(
            &tmp_root,
            tsc,
            local_go,
            docker_go_img,
        ));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-ts-node-server<->clients".to_string(),
            target: "typescript-node-server<->py-httpx+go+rs".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for typescript-node-server client<->server interop test"
                .to_string(),
        });
    }

    // 11. Generated `php-server` (PHP 8.3 `php -S` HTTP server) <-> generated
    //     `typescript-fetch` and `python-httpx` (async) clients live wire interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_php_server_client_server_interop_live(
            &tmp_root,
            tsc,
            local_php,
            docker_php_img,
        ));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-php-server<->clients".to_string(),
            target: "php-server<->ts+py-httpx".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for php-server client<->server interop test".to_string(),
        });
    }

    // 12. Generated `typescript-mcp-server` (zero-dependency MCP JSON-RPC 2.0 AI tool server) <->
    //     generated `rust-axum` live HTTP server interop!
    if let Some(tsc) = tsc_bin {
        results.push(run_ts_mcp_server_rust_axum_live(&tmp_root, tsc));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-mcp-server<->rust-axum".to_string(),
            target: "typescript-mcp-server<->rust-axum".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for typescript-mcp-server live test".to_string(),
        });
    }

    // 13. Generated `java-httpclient` (JDK 21 async/sync HttpClient + CompletableFuture) <->
    //     BOTH live generated `java-server` AND live generated `go-server`!
    results.push(run_java_httpclient_java_and_go_servers_live(
        &tmp_root,
        local_go,
        docker_go_img,
        local_javac,
        docker_java_img,
    ));

    // 14. Generated `python-stdlib-server` (zero-dep Python 3.12+ ThreadingHTTPServer) <->
    //     generated `java-httpclient` (JDK 21), `typescript-fetch`, and `go` clients live!
    if let Some(tsc) = tsc_bin {
        results.push(run_python_stdlib_server_interop_live(
            &tmp_root,
            tsc,
            local_go,
            docker_go_img,
            local_javac,
            docker_java_img,
        ));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-python-stdlib-server<->clients".to_string(),
            target: "python-stdlib-server<->java-httpclient+ts+go".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "tsc not available for python-stdlib-server interop test".to_string(),
        });
    }

    // 15. Generated `rust-cli` standalone binary <-> live generated `rust-axum` HTTP server!
    results.push(run_rust_cli_rust_axum_live(&tmp_root));

    // 16. Generated `rust-mcp-server` standalone STDIO MCP binary <-> live generated `rust-axum` HTTP server!
    results.push(run_rust_mcp_server_rust_axum_live(&tmp_root));

    // 17. Generated `go-cli` standalone binary <-> live generated `go-server` HTTP server!
    results.push(run_go_cli_go_server_live(
        &tmp_root,
        local_go,
        docker_go_img,
    ));

    // 18. Generated `typescript-node-cli` <-> live generated `typescript-node-server` HTTP server!
    if let Some(tsc) = tsc_bin {
        results.push(run_ts_node_cli_ts_node_server_live(&tmp_root, tsc));
    } else {
        results.push(RuntimeTestResult {
            suite: "petstore-ts-node-cli<->ts-node-server".to_string(),
            target: "typescript-node-cli<->typescript-node-server".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail:
                "tsc not available for typescript-node-cli <-> typescript-node-server live test"
                    .to_string(),
        });
    }

    // 19. Generated `php-cli` (strict PHP 8.3 stream transport) <-> live generated `php-server` (`php -S`)!
    results.push(run_php_cli_php_server_live(
        &tmp_root,
        local_php,
        docker_php_img,
    ));

    // 20. Generated `python-cli` (zero-dep argparse + urllib.request CLI) <-> live generated `python-stdlib-server` (`ThreadingHTTPServer`)!
    results.push(run_python_cli_python_stdlib_server_live(&tmp_root));

    // 21. Generated `java-cli` (zero-dep JDK 21 java.net.http.HttpClient CLI) <-> live generated `java-server` (JDK 21 `HttpServer`)!
    results.push(run_java_cli_java_server_live(
        &tmp_root,
        local_javac,
        docker_java_img,
    ));

    results
}

fn run_ts_fetch_live(server: &MockServer, tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let opts = GeneratorOptions::default();
    let base_dir = tmp_root.join("ts-fetch");
    for (name, rel) in [
        ("petstore", "fixtures/01_petstore_crud.yaml"),
        ("billing", "fixtures/02_billing_invoicing.json"),
        ("auth", "fixtures/09_security_schemes.json"),
    ] {
        let src = base_dir.join(format!("{name}-src"));
        let dist = base_dir.join(format!("{name}-dist"));
        if let Err(e) = generate_fixture_sdk(rel, Target::TypescriptFetch, &opts, &src)
            .and_then(|_| compile_ts_to_cjs(&src, &dist, tsc))
        {
            return RuntimeTestResult {
                suite: "petstore+billing+auth".to_string(),
                target: "typescript-fetch".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
    }

    let driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const root = process.argv[3];

async function main() {
  // ---- 1. Petstore CRUD ----
  const petstore = require(path.join(root, 'petstore-dist'));
  const petCfg = new petstore.Configuration({ basePath: baseUrl });
  const petApi = new petstore.PetApi(petCfg);
  const storeApi = new petstore.StoreApi(petCfg);

  const pets = await petApi.listPets({
    limit: 10,
    status: [petstore.PetStatus.Available, petstore.PetStatus.Pending],
    xRequestID: 'req-ts-fetch-01',
  });
  assert.equal(pets.length, 1);
  assert.equal(pets[0].name, 'Rex');
  assert.ok(pets[0].birthDate instanceof Date, 'birthDate must deserialize to Date');
  assert.equal(pets[0].birthDate.toISOString().slice(0, 10), '2023-05-14');

  const created = await petApi.createPet({
    newPet: {
      name: 'Mochi',
      photoUrls: ['https://img.example.com/mochi.jpg'],
      status: petstore.PetStatus.Available,
      category: { id: 2, name: 'Cats' },
    },
  });
  assert.equal(created.id, 42);
  assert.equal(created.name, 'Mochi');
  assert.ok(created.birthDate instanceof Date);

  // Verify FromJSON/ToJSON round-trip
  const wirePet = petstore.PetToJSON(created);
  assert.equal(wirePet.name, 'Mochi');
  assert.equal(wirePet.birthDate, '2024-02-01');
  assert.equal(wirePet.id, undefined, 'readOnly id omitted in ToJSON');

  // Verify 404 ResponseError
  let got404 = false;
  try {
    await petApi.getPetById({ petId: 999 });
  } catch (err) {
    assert.ok(err instanceof petstore.ResponseError);
    assert.equal(err.response.status, 404);
    got404 = true;
  }
  assert.ok(got404, 'expected 404 ResponseError');

  const shipDate = new Date('2026-06-15T10:30:00.000Z');
  const order = await storeApi.placeOrder({
    order: { petId: 42, quantity: 2, shipDate, complete: false },
  });
  assert.ok(order.shipDate instanceof Date);
  assert.equal(order.shipDate.toISOString(), '2026-06-15T10:30:00.000Z');

  // ---- 2. Billing / Invoicing ----
  const billing = require(path.join(root, 'billing-dist'));
  const billCfg = new billing.Configuration({ basePath: baseUrl });
  const invApi = new billing.InvoicesApi(billCfg);

  const page = await invApi.listInvoices({ pageSize: 25, status: billing.InvoiceStatus.Open });
  assert.equal(page.pageInfo.hasMore, true);
  assert.equal(page.data[0].subtotal.amountMinor, 14700);
  assert.ok(page.data[0].issuedAt instanceof Date);
  assert.ok(page.data[0].customer.createdAt instanceof Date);

  const finalized = await invApi.finalizeInvoice({
    invoiceId: 'inv-new-002',
    idempotencyKey: 'idem-ts-fetch-99',
  });
  assert.equal(finalized.status, billing.InvoiceStatus.Open);

  // 422 error handling
  let got422 = false;
  try {
    await invApi.createInvoice({
      invoiceDraft: {
        customerId: '11111111-2222-3333-4444-555555555555',
        currency: billing.Currency.Eur,
        lineItems: [],
        memo: 'TRIGGER_422',
      },
    });
  } catch (err) {
    assert.ok(err instanceof billing.ResponseError);
    assert.equal(err.response.status, 422);
    got422 = true;
  }
  assert.ok(got422, 'expected 422 ResponseError');

  // ---- 3. Auth Schemes + snake_case <-> camelCase wire round-trip ----
  const auth = require(path.join(root, 'auth-dist'));
  const authCfg = new auth.Configuration({
    basePath: baseUrl,
    accessToken: 'jwt-secret-token',
    apiKey: (name) => (name === 'X-API-Key' ? 'hdr-key-999' : 'qry-key-777'),
    username: 'alice',
    password: 's3cr3t',
  });
  const secretsApi = new auth.SecretsApi(authCfg);
  const authApi = new auth.AuthApi(authCfg);
  const sysApi = new auth.SystemApi(authCfg);

  const secrets = await secretsApi.listSecrets();
  assert.equal(secrets[0].key, 'db_password');
  assert.ok(secrets[0].rotatedAt instanceof Date);

  const newSecret = await secretsApi.createSecret({
    secretInput: { key: 'stripe_key', value: 'sk_live_x', ttlSeconds: 7200 },
  });
  assert.equal(newSecret.key, 'stripe_key');

  const readSec = await secretsApi.readSecret({ key: 'stripe_key' });
  assert.equal(readSec.version, 5);

  const tok = await authApi.issueToken();
  assert.equal(tok.accessToken, 'tok_live_abc123');
  assert.equal(tok.expiresIn, 3600);
  const tokWire = auth.TokenResponseToJSON(tok);
  assert.equal(tokWire.access_token, 'tok_live_abc123');
  assert.equal(tokWire.expires_in, 3600);

  const health = await sysApi.healthCheck();
  assert.equal(health, 'healthy');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

    let driver_path = base_dir.join("driver.cjs");
    if let Err(e) = fs::write(&driver_path, driver) {
        return RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-fetch".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = server.take_recorded();
    let abs_base = fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
    let out = Command::new("node")
        .arg(&driver_path)
        .arg(server.base_url())
        .arg(&abs_base)
        .output();

    let recorded = server.take_recorded();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&recorded, "req-ts-fetch-01", "idem-ts-fetch-99") {
                Ok(n) => RuntimeTestResult {
                    suite: "petstore+billing+auth".to_string(),
                    target: "typescript-fetch".to_string(),
                    passed: true,
                    requests_verified: n,
                    elapsed_ms,
                    detail: format!(
                        "{n} live HTTP requests & FromJSON/ToJSON/auth/404/422 verified"
                    ),
                },
                Err(e) => RuntimeTestResult {
                    suite: "petstore+billing+auth".to_string(),
                    target: "typescript-fetch".to_string(),
                    passed: false,
                    requests_verified: recorded.len(),
                    elapsed_ms,
                    detail: format!("server-side assertion failed: {e}"),
                },
            }
        }
        Ok(o) => RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-fetch".to_string(),
            passed: false,
            requests_verified: recorded.len(),
            elapsed_ms,
            detail: format!(
                "node driver failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-fetch".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to launch node: {e}"),
        },
    }
}

fn run_ts_axios_live(server: &MockServer, tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let opts = GeneratorOptions::default();
    let base_dir = tmp_root.join("ts-axios");
    for (name, rel) in [
        ("petstore", "fixtures/01_petstore_crud.yaml"),
        ("billing", "fixtures/02_billing_invoicing.json"),
        ("auth", "fixtures/09_security_schemes.json"),
    ] {
        let src = base_dir.join(format!("{name}-src"));
        let dist = base_dir.join(format!("{name}-dist"));
        if let Err(e) = generate_fixture_sdk(rel, Target::TypescriptAxios, &opts, &src)
            .and_then(|_| compile_ts_to_cjs(&src, &dist, tsc))
        {
            return RuntimeTestResult {
                suite: "petstore+billing+auth".to_string(),
                target: "typescript-axios".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
    }

    let driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const root = process.argv[3];

async function main() {
  // ---- 1. Petstore CRUD ----
  const petstore = require(path.join(root, 'petstore-dist'));
  const petCfg = new petstore.Configuration({ basePath: baseUrl });
  const petApi = new petstore.PetApi(petCfg);
  const storeApi = new petstore.StoreApi(petCfg);

  const petsResp = await petApi.listPets(
    10,
    [petstore.PetStatus.Available, petstore.PetStatus.Pending],
    'req-ts-axios-01',
  );
  assert.equal(petsResp.status, 200);
  assert.equal(petsResp.data.length, 1);
  assert.equal(petsResp.data[0].name, 'Rex');
  assert.ok(petsResp.data[0].birthDate instanceof Date);

  const createdResp = await petApi.createPet({
    name: 'Mochi',
    photoUrls: ['https://img.example.com/mochi.jpg'],
    status: petstore.PetStatus.Available,
    category: { id: 2, name: 'Cats' },
  });
  assert.equal(createdResp.status, 201);
  assert.equal(createdResp.data.id, 42);
  assert.ok(createdResp.data.birthDate instanceof Date);

  let got404 = false;
  try {
    await petApi.getPetById(999);
  } catch (err) {
    assert.ok(err instanceof petstore.AxiosApiError);
    assert.equal(err.status, 404);
    got404 = true;
  }
  assert.ok(got404, 'expected 404 AxiosApiError');

  const shipDate = new Date('2026-06-15T10:30:00.000Z');
  const orderResp = await storeApi.placeOrder({
    petId: 42,
    quantity: 2,
    shipDate,
    complete: false,
  });
  assert.ok(orderResp.data.shipDate instanceof Date);
  assert.equal(orderResp.data.shipDate.toISOString(), '2026-06-15T10:30:00.000Z');

  // ---- 2. Billing ----
  const billing = require(path.join(root, 'billing-dist'));
  const billCfg = new billing.Configuration({ basePath: baseUrl });
  const invApi = new billing.InvoicesApi(billCfg);

  const pageResp = await invApi.listInvoices(undefined, 25, billing.InvoiceStatus.Open);
  assert.equal(pageResp.data.pageInfo.hasMore, true);
  assert.ok(pageResp.data.data[0].issuedAt instanceof Date);

  const finResp = await invApi.finalizeInvoice('inv-new-002', 'idem-ts-axios-99');
  assert.equal(finResp.data.status, billing.InvoiceStatus.Open);

  let got422 = false;
  try {
    await invApi.createInvoice({
      customerId: '11111111-2222-3333-4444-555555555555',
      currency: billing.Currency.Eur,
      lineItems: [],
      memo: 'TRIGGER_422',
    });
  } catch (err) {
    assert.ok(err instanceof billing.AxiosApiError);
    assert.equal(err.status, 422);
    got422 = true;
  }
  assert.ok(got422, 'expected 422 AxiosApiError');

  // ---- 3. Auth Schemes ----
  const auth = require(path.join(root, 'auth-dist'));
  const authCfg = new auth.Configuration({
    basePath: baseUrl,
    accessToken: 'jwt-secret-token',
    apiKey: (name) => (name === 'X-API-Key' ? 'hdr-key-999' : 'qry-key-777'),
    username: 'alice',
    password: 's3cr3t',
  });
  const secretsApi = new auth.SecretsApi(authCfg);
  const authApi = new auth.AuthApi(authCfg);
  const sysApi = new auth.SystemApi(authCfg);

  const secResp = await secretsApi.listSecrets();
  assert.equal(secResp.data[0].key, 'db_password');

  const newSec = await secretsApi.createSecret({
    key: 'stripe_key',
    value: 'sk_live_x',
    ttlSeconds: 7200,
  });
  assert.equal(newSec.status, 201);

  const readSec = await secretsApi.readSecret('stripe_key');
  assert.equal(readSec.data.version, 5);

  const tokResp = await authApi.issueToken();
  assert.equal(tokResp.data.accessToken, 'tok_live_abc123');
  assert.equal(tokResp.data.expiresIn, 3600);

  const healthResp = await sysApi.healthCheck();
  assert.equal(healthResp.data, 'healthy');
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

    let driver_path = base_dir.join("driver.cjs");
    if let Err(e) = fs::write(&driver_path, driver) {
        return RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-axios".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = server.take_recorded();
    let abs_base = fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
    let out = Command::new("node")
        .arg(&driver_path)
        .arg(server.base_url())
        .arg(&abs_base)
        .output();

    let recorded = server.take_recorded();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&recorded, "req-ts-axios-01", "idem-ts-axios-99") {
                Ok(n) => RuntimeTestResult {
                    suite: "petstore+billing+auth".to_string(),
                    target: "typescript-axios".to_string(),
                    passed: true,
                    requests_verified: n,
                    elapsed_ms,
                    detail: format!(
                        "{n} live HTTP requests & AxiosResponse<T>/auth/404/422 verified"
                    ),
                },
                Err(e) => RuntimeTestResult {
                    suite: "petstore+billing+auth".to_string(),
                    target: "typescript-axios".to_string(),
                    passed: false,
                    requests_verified: recorded.len(),
                    elapsed_ms,
                    detail: format!("server-side assertion failed: {e}"),
                },
            }
        }
        Ok(o) => RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-axios".to_string(),
            passed: false,
            requests_verified: recorded.len(),
            elapsed_ms,
            detail: format!(
                "node driver failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite: "petstore+billing+auth".to_string(),
            target: "typescript-axios".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to launch node: {e}"),
        },
    }
}

fn run_python_live(server: &MockServer, tmp_root: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let base_dir = tmp_root.join("python");
    for (pkg, rel) in [
        ("petstore_sdk", "fixtures/01_petstore_crud.yaml"),
        ("billing_sdk", "fixtures/02_billing_invoicing.json"),
        ("auth_sdk", "fixtures/09_security_schemes.json"),
        ("formats_sdk", "fixtures/20_formats_and_edge_cases.yaml"),
    ] {
        let opts = GeneratorOptions {
            package_name: Some(pkg.to_string()),
            ..GeneratorOptions::default()
        };
        if let Err(e) = generate_fixture_sdk(rel, Target::Python, &opts, &base_dir.join(pkg)) {
            return RuntimeTestResult {
                suite: "petstore+billing+auth+formats".to_string(),
                target: "python".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
    }

    let driver = r#"
import datetime
import decimal
import os
import sys

base_url = sys.argv[1]
root = sys.argv[2]

for pkg in ("petstore_sdk", "billing_sdk", "auth_sdk", "formats_sdk"):
    sys.path.insert(0, os.path.join(root, pkg))

import petstore_sdk
import billing_sdk
import auth_sdk
import formats_sdk

# ---- 1. Petstore CRUD ----
pet_client = petstore_sdk.ApiClient(petstore_sdk.Configuration(host=base_url))
pet_api = petstore_sdk.PetApi(pet_client)
store_api = petstore_sdk.StoreApi(pet_client)

pets = pet_api.list_pets(
    limit=10,
    status=[petstore_sdk.PetStatus.AVAILABLE, petstore_sdk.PetStatus.PENDING],
    x_request_id="req-py-01",
)
assert len(pets) == 1
assert pets[0].name == "Rex"
assert pets[0].birth_date == datetime.date(2023, 5, 14)

created = pet_api.create_pet(
    petstore_sdk.NewPet(
        name="Mochi",
        photo_urls=["https://img.example.com/mochi.jpg"],
        status=petstore_sdk.PetStatus.AVAILABLE,
        category=petstore_sdk.Category(id=2, name="Cats"),
    )
)
assert created.id == 42
assert created.birth_date == datetime.date(2024, 2, 1)
wire = created.to_dict()
assert wire["photoUrls"] == ["https://img.example.com/mochi.jpg"]
assert wire["birthDate"] == "2024-02-01"
assert petstore_sdk.Pet.from_dict(wire) == created

got_404 = False
try:
    pet_api.get_pet_by_id(999)
except petstore_sdk.ApiException as exc:
    assert exc.status == 404
    got_404 = True
assert got_404, "expected 404 ApiException"

ship_dt = datetime.datetime(2026, 6, 15, 10, 30, 0, tzinfo=datetime.timezone.utc)
order = store_api.place_order(
    petstore_sdk.Order(pet_id=42, quantity=2, ship_date=ship_dt, complete=False)
)
assert order.ship_date == ship_dt
assert order.complete is True

# ---- 2. Billing / Invoicing ----
bill_client = billing_sdk.ApiClient(billing_sdk.Configuration(host=base_url))
inv_api = billing_sdk.InvoicesApi(bill_client)

page = inv_api.list_invoices(page_size=25, status=billing_sdk.InvoiceStatus.OPEN)
assert page.page_info.has_more is True
assert page.data[0].subtotal.amount_minor == 14700
assert isinstance(page.data[0].issued_at, datetime.datetime)

fin = inv_api.finalize_invoice("inv-new-002", "idem-py-99")
assert fin.status == billing_sdk.InvoiceStatus.OPEN

got_422 = False
try:
    inv_api.create_invoice(
        billing_sdk.InvoiceDraft(
            customer_id="11111111-2222-3333-4444-555555555555",
            currency=billing_sdk.Currency.EUR,
            line_items=[],
            memo="TRIGGER_422",
        )
    )
except billing_sdk.ApiException as exc:
    assert exc.status == 422
    got_422 = True
assert got_422, "expected 422 ApiException"

# ---- 3. Security Schemes + Auth Headers/Query/Basic ----
auth_cfg = auth_sdk.Configuration(
    host=base_url,
    access_token="jwt-secret-token",
    api_key={"apiKeyHeader": "hdr-key-999", "apiKeyQuery": "qry-key-777"},
    username="alice",
    password="s3cr3t",
)
auth_client = auth_sdk.ApiClient(auth_cfg)
secrets_api = auth_sdk.SecretsApi(auth_client)
auth_api = auth_sdk.AuthApi(auth_client)
sys_api = auth_sdk.SystemApi(auth_client)

secrets = secrets_api.list_secrets()
assert secrets[0].key == "db_password"
assert isinstance(secrets[0].rotated_at, datetime.datetime)

created_sec = secrets_api.create_secret(
    auth_sdk.SecretInput(key="stripe_key", value="sk_live_x", ttl_seconds=7200)
)
assert created_sec.key == "stripe_key"

read_sec = secrets_api.read_secret("stripe_key")
assert read_sec.version == 5

tok = auth_api.issue_token()
assert tok.access_token == "tok_live_abc123"
assert tok.expires_in == 3600

assert sys_api.health_check() == "healthy"

# ---- 4. Decimal precision + Typed 422 Error Model ----
fmt_cfg = formats_sdk.Configuration(
    host=base_url,
    access_token="jwt-secret-token",
    api_key={"apiKeyHeader": "hdr-key-999"},
)
transfers_api = formats_sdk.TransfersApi(formats_sdk.ApiClient(fmt_cfg))
tr = transfers_api.create_transfer(
    formats_sdk.TransferRequest(
        source_account_id="11111111-1111-1111-1111-111111111111",
        target_account_id="22222222-2222-2222-2222-222222222222",
        amount=decimal.Decimal("1234.5678"),
        value_date=datetime.date(2026, 5, 1),
    )
)
assert tr.amount == decimal.Decimal("1234.5678")
assert tr.fee == decimal.Decimal("0.25")
assert tr.settled_at is None

got_typed_422 = False
try:
    transfers_api.create_transfer(
        formats_sdk.TransferRequest(
            source_account_id="11111111-1111-1111-1111-111111111111",
            target_account_id="22222222-2222-2222-2222-222222222222",
            amount=decimal.Decimal("-1.00"),
            value_date=datetime.date(2026, 5, 1),
        )
    )
except formats_sdk.ApiException as exc:
    assert exc.status == 422
    assert isinstance(exc.model, formats_sdk.ValidationError)
    assert exc.model.code == "NEGATIVE_AMOUNT"
    assert exc.model.issues[0].field == "amount"
    got_typed_422 = True
assert got_typed_422, "expected typed 422 ValidationError model"
"#;

    let driver_path = base_dir.join("driver.py");
    if let Err(e) = fs::write(&driver_path, driver) {
        return RuntimeTestResult {
            suite: "petstore+billing+auth+formats".to_string(),
            target: "python".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = server.take_recorded();
    let out = Command::new("python3")
        .arg(&driver_path)
        .arg(server.base_url())
        .arg(&base_dir)
        .output();

    let recorded = server.take_recorded();
    let sync_n = match out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&recorded, "req-py-01", "idem-py-99") {
                Ok(n) => n,
                Err(e) => {
                    return RuntimeTestResult {
                        suite: "petstore+billing+auth+formats".to_string(),
                        target: "python+python-httpx".to_string(),
                        passed: false,
                        requests_verified: recorded.len(),
                        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                        detail: format!("sync python server-side assertion failed: {e}"),
                    };
                }
            }
        }
        Ok(o) => {
            return RuntimeTestResult {
                suite: "petstore+billing+auth+formats".to_string(),
                target: "python+python-httpx".to_string(),
                passed: false,
                requests_verified: recorded.len(),
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!(
                    "python3 sync driver failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite: "petstore+billing+auth+formats".to_string(),
                target: "python+python-httpx".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to launch python3: {e}"),
            };
        }
    };

    // Part B: Modern async `python-httpx` SDK live execution via `asyncio.run(...)`
    let httpx_dir = tmp_root.join("python-httpx");
    for (pkg, rel) in [
        ("petstore_async_sdk", "fixtures/01_petstore_crud.yaml"),
        ("billing_async_sdk", "fixtures/02_billing_invoicing.json"),
        ("auth_async_sdk", "fixtures/09_security_schemes.json"),
        (
            "formats_async_sdk",
            "fixtures/20_formats_and_edge_cases.yaml",
        ),
    ] {
        let opts = GeneratorOptions {
            package_name: Some(pkg.to_string()),
            ..GeneratorOptions::default()
        };
        if let Err(e) = generate_fixture_sdk(rel, Target::PythonHttpx, &opts, &httpx_dir.join(pkg))
        {
            return RuntimeTestResult {
                suite: "petstore+billing+auth+formats".to_string(),
                target: "python+python-httpx".to_string(),
                passed: false,
                requests_verified: sync_n,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("python-httpx codegen failed: {e}"),
            };
        }
    }

    let async_driver = r#"
import asyncio
import datetime
import decimal
import os
import sys

base_url = sys.argv[1]
root = sys.argv[2]

for pkg in ("petstore_async_sdk", "billing_async_sdk", "auth_async_sdk", "formats_async_sdk"):
    sys.path.insert(0, os.path.join(root, pkg))

import petstore_async_sdk
import billing_async_sdk
import auth_async_sdk
import formats_async_sdk

async def main() -> None:
    # ---- 1. Petstore CRUD (async with AsyncApiClient) ----
    async with petstore_async_sdk.AsyncApiClient(
        petstore_async_sdk.Configuration(host=base_url)
    ) as pet_client:
        pet_api = petstore_async_sdk.PetApi(pet_client)
        store_api = petstore_async_sdk.StoreApi(pet_client)

        pets = await pet_api.list_pets(
            limit=10,
            status=[petstore_async_sdk.PetStatus.AVAILABLE, petstore_async_sdk.PetStatus.PENDING],
            x_request_id="req-py-httpx-01",
        )
        assert len(pets) == 1
        assert pets[0].name == "Rex"
        assert pets[0].birth_date == datetime.date(2023, 5, 14)

        created = await pet_api.create_pet(
            petstore_async_sdk.NewPet(
                name="Mochi",
                photo_urls=["https://img.example.com/mochi.jpg"],
                status=petstore_async_sdk.PetStatus.AVAILABLE,
                category=petstore_async_sdk.Category(id=2, name="Cats"),
            )
        )
        assert created.id == 42
        assert created.birth_date == datetime.date(2024, 2, 1)
        # Verify Pydantic-v2-compatible aliases (`model_dump` / `model_validate`)
        wire = created.model_dump()
        assert wire["photoUrls"] == ["https://img.example.com/mochi.jpg"]
        assert petstore_async_sdk.Pet.model_validate(wire) == created

        got_404 = False
        try:
            await pet_api.get_pet_by_id(999)
        except petstore_async_sdk.ApiException as exc:
            assert exc.status == 404
            got_404 = True
        assert got_404, "expected 404 ApiException"

        ship_dt = datetime.datetime(2026, 6, 15, 10, 30, 0, tzinfo=datetime.timezone.utc)
        order = await store_api.place_order(
            petstore_async_sdk.Order(pet_id=42, quantity=2, ship_date=ship_dt, complete=False)
        )
        assert order.ship_date == ship_dt
        assert order.complete is True

    # ---- 2. Billing / Invoicing ----
    async with billing_async_sdk.AsyncApiClient(
        billing_async_sdk.Configuration(host=base_url)
    ) as bill_client:
        inv_api = billing_async_sdk.InvoicesApi(bill_client)
        page = await inv_api.list_invoices(
            page_size=25, status=billing_async_sdk.InvoiceStatus.OPEN
        )
        assert page.page_info.has_more is True
        assert page.data[0].subtotal.amount_minor == 14700
        assert isinstance(page.data[0].issued_at, datetime.datetime)

        fin = await inv_api.finalize_invoice("inv-new-002", "idem-py-httpx-99")
        assert fin.status == billing_async_sdk.InvoiceStatus.OPEN

        got_422 = False
        try:
            await inv_api.create_invoice(
                billing_async_sdk.InvoiceDraft(
                    customer_id="11111111-2222-3333-4444-555555555555",
                    currency=billing_async_sdk.Currency.EUR,
                    line_items=[],
                    memo="TRIGGER_422",
                )
            )
        except billing_async_sdk.ApiException as exc:
            assert exc.status == 422
            got_422 = True
        assert got_422, "expected 422 ApiException"

    # ---- 3. Security Schemes (Bearer, Header/Query API Key, Basic) ----
    auth_cfg = auth_async_sdk.Configuration(
        host=base_url,
        access_token="jwt-secret-token",
        api_key={"apiKeyHeader": "hdr-key-999", "apiKeyQuery": "qry-key-777"},
        username="alice",
        password="s3cr3t",
    )
    async with auth_async_sdk.AsyncApiClient(auth_cfg) as auth_client:
        secrets_api = auth_async_sdk.SecretsApi(auth_client)
        auth_api = auth_async_sdk.AuthApi(auth_client)
        sys_api = auth_async_sdk.SystemApi(auth_client)

        secrets = await secrets_api.list_secrets()
        assert secrets[0].key == "db_password"
        created_sec = await secrets_api.create_secret(
            auth_async_sdk.SecretInput(key="stripe_key", value="sk_live_x", ttl_seconds=7200)
        )
        assert created_sec.key == "stripe_key"
        read_sec = await secrets_api.read_secret("stripe_key")
        assert read_sec.version == 5
        tok = await auth_api.issue_token()
        assert tok.access_token == "tok_live_abc123"
        assert await sys_api.health_check() == "healthy"

    # ---- 4. Decimal precision + Typed 422 Error Model ----
    fmt_cfg = formats_async_sdk.Configuration(
        host=base_url,
        access_token="jwt-secret-token",
        api_key={"apiKeyHeader": "hdr-key-999"},
    )
    async with formats_async_sdk.AsyncApiClient(fmt_cfg) as fmt_client:
        transfers_api = formats_async_sdk.TransfersApi(fmt_client)
        tr = await transfers_api.create_transfer(
            formats_async_sdk.TransferRequest(
                source_account_id="11111111-1111-1111-1111-111111111111",
                target_account_id="22222222-2222-2222-2222-222222222222",
                amount=decimal.Decimal("1234.5678"),
                value_date=datetime.date(2026, 5, 1),
            )
        )
        assert tr.amount == decimal.Decimal("1234.5678")
        assert tr.fee == decimal.Decimal("0.25")
        assert tr.settled_at is None

        got_typed_422 = False
        try:
            await transfers_api.create_transfer(
                formats_async_sdk.TransferRequest(
                    source_account_id="11111111-1111-1111-1111-111111111111",
                    target_account_id="22222222-2222-2222-2222-222222222222",
                    amount=decimal.Decimal("-1.00"),
                    value_date=datetime.date(2026, 5, 1),
                )
            )
        except formats_async_sdk.ApiException as exc:
            assert exc.status == 422
            assert isinstance(exc.model, formats_async_sdk.ValidationError)
            assert exc.model.code == "NEGATIVE_AMOUNT"
            assert exc.model.issues[0].field == "amount"
            got_typed_422 = True
        assert got_typed_422, "expected typed 422 ValidationError model"

asyncio.run(main())
"#;

    let async_driver_path = httpx_dir.join("async_driver.py");
    if let Err(e) = fs::write(&async_driver_path, async_driver) {
        return RuntimeTestResult {
            suite: "petstore+billing+auth+formats".to_string(),
            target: "python+python-httpx".to_string(),
            passed: false,
            requests_verified: sync_n,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = server.take_recorded();
    let async_out = Command::new("python3")
        .arg(&async_driver_path)
        .arg(server.base_url())
        .arg(&httpx_dir)
        .output();

    let async_recorded = server.take_recorded();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match async_out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&async_recorded, "req-py-httpx-01", "idem-py-httpx-99") {
                Ok(async_n) => RuntimeTestResult {
                    suite: "petstore+billing+auth+formats".to_string(),
                    target: "python+python-httpx".to_string(),
                    passed: true,
                    requests_verified: sync_n + async_n,
                    elapsed_ms,
                    detail: format!(
                        "{} live HTTP requests verified ({sync_n} sync `python` + {async_n} async `python-httpx` asyncio/model_validate/Decimal/auth/typed-422)",
                        sync_n + async_n
                    ),
                },
                Err(e) => RuntimeTestResult {
                    suite: "petstore+billing+auth+formats".to_string(),
                    target: "python+python-httpx".to_string(),
                    passed: false,
                    requests_verified: sync_n + async_recorded.len(),
                    elapsed_ms,
                    detail: format!("async python-httpx server-side assertion failed: {e}"),
                },
            }
        }
        Ok(o) => RuntimeTestResult {
            suite: "petstore+billing+auth+formats".to_string(),
            target: "python+python-httpx".to_string(),
            passed: false,
            requests_verified: sync_n + async_recorded.len(),
            elapsed_ms,
            detail: format!(
                "python3 async driver failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite: "petstore+billing+auth+formats".to_string(),
            target: "python+python-httpx".to_string(),
            passed: false,
            requests_verified: sync_n,
            elapsed_ms,
            detail: format!("failed to launch python3 async driver: {e}"),
        },
    }
}

fn run_go_live(
    server: &MockServer,
    tmp_root: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore+billing+auth".to_string();
    if !local_go && docker_go_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: "go".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `go` nor Docker golang image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("go");
    for (pkg, rel) in [
        ("petstore", "fixtures/01_petstore_crud.yaml"),
        ("billing", "fixtures/02_billing_invoicing.json"),
        ("auth", "fixtures/09_security_schemes.json"),
    ] {
        let mut props = BTreeMap::new();
        props.insert(
            "moduleName".to_string(),
            format!("example.com/runtime/{pkg}"),
        );
        let opts = GeneratorOptions {
            package_name: Some(pkg.to_string()),
            additional_properties: props,
            ..GeneratorOptions::default()
        };
        if let Err(e) = generate_fixture_sdk(rel, Target::Go, &opts, &base_dir.join(pkg)) {
            return RuntimeTestResult {
                suite,
                target: "go".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
    }

    let go_mod = r#"module example.com/runtime

go 1.21

require (
	example.com/runtime/petstore v0.0.0
	example.com/runtime/billing v0.0.0
	example.com/runtime/auth v0.0.0
)

replace (
	example.com/runtime/petstore => ./petstore
	example.com/runtime/billing => ./billing
	example.com/runtime/auth => ./auth
)
"#;

    let go_test = r#"package runtime_test

import (
	"context"
	"errors"
	"os"
	"testing"
	"time"

	"example.com/runtime/auth"
	"example.com/runtime/billing"
	"example.com/runtime/petstore"
)

func TestLiveHttpContracts(t *testing.T) {
	baseURL := os.Getenv("MOCK_BASE_URL")
	if baseURL == "" {
		t.Fatal("MOCK_BASE_URL not set")
	}
	ctx := context.Background()

	// ---- 1. Petstore CRUD ----
	petCfg := petstore.NewConfiguration()
	petCfg.Servers = []petstore.ServerConfiguration{{URL: baseURL}}
	petClient := petstore.NewAPIClient(petCfg)

	pets, resp, err := petClient.PetAPI.ListPets(ctx).
		Limit(10).
		Status([]petstore.PetStatus{petstore.PET_STATUS_AVAILABLE, petstore.PET_STATUS_PENDING}).
		XRequestID("req-go-01").
		Execute()
	if err != nil {
		t.Fatalf("ListPets failed: %v", err)
	}
	if resp.StatusCode != 200 || len(pets) != 1 || pets[0].Name != "Rex" {
		t.Fatalf("unexpected ListPets result: status=%d pets=%+v", resp.StatusCode, pets)
	}
	if pets[0].GetBirthDate() != "2023-05-14" {
		t.Fatalf("unexpected birthDate: %q", pets[0].GetBirthDate())
	}

	newPet := petstore.NewNewPet("Mochi")
	newPet.SetPhotoUrls([]string{"https://img.example.com/mochi.jpg"})
	newPet.SetStatus(petstore.PET_STATUS_AVAILABLE)
	cat := petstore.NewCategory()
	cat.SetId(2)
	cat.SetName("Cats")
	newPet.SetCategory(*cat)
	created, resp, err := petClient.PetAPI.CreatePet(ctx).NewPet(*newPet).Execute()
	if err != nil {
		t.Fatalf("CreatePet failed: %v", err)
	}
	if resp.StatusCode != 201 || created.GetId() != 42 || created.Name != "Mochi" {
		t.Fatalf("unexpected CreatePet result: status=%d pet=%+v", resp.StatusCode, created)
	}

	// Verify 404 GenericOpenAPIError
	_, resp404, err404 := petClient.PetAPI.GetPetById(ctx, 999).Execute()
	if err404 == nil {
		t.Fatal("expected 404 error from GetPetById(999)")
	}
	var petErr *petstore.GenericOpenAPIError
	if !errors.As(err404, &petErr) || petErr.StatusCode() != 404 || resp404.StatusCode != 404 {
		t.Fatalf("expected GenericOpenAPIError(404), got %T (%v)", err404, err404)
	}

	shipDate := time.Date(2026, 6, 15, 10, 30, 0, 0, time.UTC)
	orderReq := petstore.NewOrder()
	orderReq.SetPetId(42)
	orderReq.SetQuantity(2)
	orderReq.SetShipDate(shipDate)
	orderReq.SetComplete(false)
	order, _, err := petClient.StoreAPI.PlaceOrder(ctx).Order(*orderReq).Execute()
	if err != nil {
		t.Fatalf("PlaceOrder failed: %v", err)
	}
	if !order.GetShipDate().Equal(shipDate) || !order.GetComplete() {
		t.Fatalf("unexpected PlaceOrder result: %+v", order)
	}

	// ---- 2. Billing / Invoicing ----
	billCfg := billing.NewConfiguration()
	billCfg.Servers = []billing.ServerConfiguration{{URL: baseURL}}
	billClient := billing.NewAPIClient(billCfg)

	page, _, err := billClient.InvoicesAPI.ListInvoices(ctx).
		PageSize(25).
		Status(billing.INVOICE_STATUS_OPEN).
		Execute()
	if err != nil {
		t.Fatalf("ListInvoices failed: %v", err)
	}
	if !page.PageInfo.HasMore || len(page.Data) != 1 || page.Data[0].Subtotal.AmountMinor != 14700 {
		t.Fatalf("unexpected ListInvoices result: %+v", page)
	}

	finalized, _, err := billClient.InvoicesAPI.FinalizeInvoice(ctx, "inv-new-002").
		IdempotencyKey("idem-go-99").
		Execute()
	if err != nil {
		t.Fatalf("FinalizeInvoice failed: %v", err)
	}
	if finalized.Status != billing.INVOICE_STATUS_OPEN {
		t.Fatalf("unexpected finalized status: %q", finalized.Status)
	}

	draft := billing.NewInvoiceDraft(billing.CURRENCY_EUR, "11111111-2222-3333-4444-555555555555", []billing.LineItem{})
	draft.SetMemo("TRIGGER_422")
	_, resp422, err422 := billClient.InvoicesAPI.CreateInvoice(ctx).InvoiceDraft(*draft).Execute()
	if err422 == nil {
		t.Fatal("expected 422 error from CreateInvoice")
	}
	var billErr *billing.GenericOpenAPIError
	if !errors.As(err422, &billErr) || billErr.StatusCode() != 422 || resp422.StatusCode != 422 {
		t.Fatalf("expected GenericOpenAPIError(422), got %T (%v)", err422, err422)
	}

	// ---- 3. Security Schemes (Bearer + APIKey header/query + Basic + text/plain) ----
	authCfg := auth.NewConfiguration()
	authCfg.Servers = []auth.ServerConfiguration{{URL: baseURL}}
	authClient := auth.NewAPIClient(authCfg)

	authCtx := context.WithValue(ctx, auth.ContextAccessToken, "jwt-secret-token")
	authCtx = context.WithValue(authCtx, auth.ContextAPIKeys, map[string]auth.APIKey{
		"apiKeyHeader": {Key: "hdr-key-999"},
		"apiKeyQuery":  {Key: "qry-key-777"},
	})
	authCtx = context.WithValue(authCtx, auth.ContextBasicAuth, auth.BasicAuth{
		UserName: "alice",
		Password: "s3cr3t",
	})

	secrets, _, err := authClient.SecretsAPI.ListSecrets(authCtx).Execute()
	if err != nil || len(secrets) != 1 || secrets[0].Key != "db_password" {
		t.Fatalf("ListSecrets failed: secrets=%+v err=%v", secrets, err)
	}

	secIn := auth.NewSecretInput("stripe_key", "sk_live_x")
	secIn.SetTtlSeconds(7200)
	createdSec, respSec, err := authClient.SecretsAPI.CreateSecret(authCtx).SecretInput(*secIn).Execute()
	if err != nil || respSec.StatusCode != 201 || createdSec.Key != "stripe_key" {
		t.Fatalf("CreateSecret failed: sec=%+v err=%v", createdSec, err)
	}

	readSec, _, err := authClient.SecretsAPI.ReadSecret(authCtx, "stripe_key").Execute()
	if err != nil || readSec.Version != 5 {
		t.Fatalf("ReadSecret failed: sec=%+v err=%v", readSec, err)
	}

	tok, _, err := authClient.AuthAPI.IssueToken(authCtx).Execute()
	if err != nil || tok.AccessToken != "tok_live_abc123" || tok.ExpiresIn != 3600 {
		t.Fatalf("IssueToken failed: tok=%+v err=%v", tok, err)
	}

	health, _, err := authClient.SystemAPI.HealthCheck(ctx).Execute()
	if err != nil || health != "healthy" {
		t.Fatalf("HealthCheck failed: health=%q err=%v", health, err)
	}
}
"#;

    if let Err(e) = fs::write(base_dir.join("go.mod"), go_mod)
        .and_then(|_| fs::write(base_dir.join("runtime_test.go"), go_test))
    {
        return RuntimeTestResult {
            suite,
            target: "go".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = server.take_recorded();
    let out = if local_go {
        Command::new("go")
            .args(["test", "-v", "-count=1", "."])
            .current_dir(&base_dir)
            .env("MOCK_BASE_URL", server.base_url())
            .output()
    } else {
        let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
        let abs_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "host",
                "-e",
                &format!("MOCK_BASE_URL={}", server.base_url()),
                "-e",
                "GOCACHE=/tmp/go-build",
                "-e",
                "GOPATH=/tmp/go",
                "-v",
                &format!("{}:/work:ro", abs_dir.display()),
                "-w",
                "/work",
                img,
                "go",
                "test",
                "-v",
                "-count=1",
                ".",
            ])
            .output()
    };

    let recorded = server.take_recorded();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&recorded, "req-go-01", "idem-go-99") {
                Ok(n) => RuntimeTestResult {
                    suite,
                    target: "go".to_string(),
                    passed: true,
                    requests_verified: n,
                    elapsed_ms,
                    detail: format!(
                        "{n} live HTTP requests & net/http/JSON/auth/GenericOpenAPIError 404/422 verified"
                    ),
                },
                Err(e) => RuntimeTestResult {
                    suite,
                    target: "go".to_string(),
                    passed: false,
                    requests_verified: recorded.len(),
                    elapsed_ms,
                    detail: format!("server-side assertion failed: {e}"),
                },
            }
        }
        Ok(o) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let snippet: String = combined.lines().take(12).collect::<Vec<_>>().join(" | ");
            RuntimeTestResult {
                suite,
                target: "go".to_string(),
                passed: false,
                requests_verified: recorded.len(),
                elapsed_ms,
                detail: format!("go test failed: {snippet}"),
            }
        }
        Err(e) => RuntimeTestResult {
            suite,
            target: "go".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to launch go test: {e}"),
        },
    }
}

fn run_rust_live(server: &MockServer, tmp_root: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore+billing+auth+formats".to_string();
    let base_dir = tmp_root.join("rust");

    for (pkg, rel) in [
        ("rt_petstore_sdk", "fixtures/01_petstore_crud.yaml"),
        ("rt_billing_sdk", "fixtures/02_billing_invoicing.json"),
        ("rt_auth_sdk", "fixtures/09_security_schemes.json"),
        ("rt_formats_sdk", "fixtures/20_formats_and_edge_cases.yaml"),
    ] {
        let opts = GeneratorOptions {
            package_name: Some(pkg.to_string()),
            ..GeneratorOptions::default()
        };
        if let Err(e) = generate_fixture_sdk(rel, Target::Rust, &opts, &base_dir.join(pkg)) {
            return RuntimeTestResult {
                suite,
                target: "rust".to_string(),
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
    }

    let ws_toml = r#"[workspace]
resolver = "2"
members = [
    "rt_petstore_sdk",
    "rt_billing_sdk",
    "rt_auth_sdk",
    "rt_formats_sdk",
    "runner",
]
"#;
    let runner_toml = r#"[package]
name = "rt_runner"
version = "0.1.0"
edition = "2021"

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
rt_petstore_sdk = { path = "../rt_petstore_sdk" }
rt_billing_sdk = { path = "../rt_billing_sdk" }
rt_auth_sdk = { path = "../rt_auth_sdk" }
rt_formats_sdk = { path = "../rt_formats_sdk" }
"#;

    let runner_test = r#"use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

struct TcpTransport;

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn send_http(
    method: &str,
    url: &str,
    query: &[(String, String)],
    headers: &BTreeMap<String, String>,
    body: Option<&[u8]>,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), String> {
    let without_scheme = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported URL scheme: {url}"))?;
    let (host_port, raw_path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/"),
    };
    let mut target = raw_path.to_string();
    if !query.is_empty() {
        target.push('?');
        for (i, (k, v)) in query.iter().enumerate() {
            if i > 0 {
                target.push('&');
            }
            target.push_str(&pct_encode(k));
            target.push('=');
            target.push_str(&pct_encode(v));
        }
    }

    let mut stream = TcpStream::connect(host_port).map_err(|e| format!("connect {host_port}: {e}"))?;
    let mut req_buf = Vec::new();
    req_buf.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    req_buf.extend_from_slice(format!("Host: {host_port}\r\n").as_bytes());
    req_buf.extend_from_slice(b"Connection: close\r\n");
    for (k, v) in headers {
        req_buf.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if let Some(bytes) = body {
        req_buf.extend_from_slice(format!("Content-Length: {}\r\n", bytes.len()).as_bytes());
    }
    req_buf.extend_from_slice(b"\r\n");
    if let Some(bytes) = body {
        req_buf.extend_from_slice(bytes);
    }
    stream.write_all(&req_buf).map_err(|e| format!("write: {e}"))?;
    stream.flush().map_err(|e| format!("flush: {e}"))?;

    let mut raw_resp = Vec::new();
    stream.read_to_end(&mut raw_resp).map_err(|e| format!("read: {e}"))?;

    let split = raw_resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let head = String::from_utf8_lossy(&raw_resp[..split]);
    let resp_body = raw_resp[split + 4..].to_vec();

    let mut lines = head.lines();
    let status_line = lines.next().ok_or_else(|| "missing status line".to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("bad status line: {status_line}"))?
        .parse()
        .map_err(|e| format!("bad status code: {e}"))?;

    let mut resp_headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, resp_headers, resp_body))
}

macro_rules! impl_tcp_transport {
    ($sdk:ident) => {
        impl $sdk::apis::HttpTransport for TcpTransport {
            fn send(
                &self,
                request: $sdk::apis::HttpRequest,
            ) -> Result<$sdk::apis::HttpResponse, String> {
                let (status, headers, body) = send_http(
                    &request.method,
                    &request.url,
                    &request.query,
                    &request.headers,
                    request.body.as_deref(),
                )?;
                Ok($sdk::apis::HttpResponse {
                    status,
                    headers,
                    body,
                })
            }
        }
    };
}

impl_tcp_transport!(rt_petstore_sdk);
impl_tcp_transport!(rt_billing_sdk);
impl_tcp_transport!(rt_auth_sdk);
impl_tcp_transport!(rt_formats_sdk);

#[test]
fn live_http_contracts() {
    let base_url = std::env::var("MOCK_BASE_URL").expect("MOCK_BASE_URL not set");
    let transport = TcpTransport;

    // ---- 1. Petstore CRUD ----
    let pet_cfg = rt_petstore_sdk::apis::Configuration::new(&base_url);
    let pet_api = rt_petstore_sdk::apis::PetApi::new(&pet_cfg, &transport);
    let store_api = rt_petstore_sdk::apis::StoreApi::new(&pet_cfg, &transport);

    let pets = pet_api
        .list_pets(
            Some(10),
            Some(vec![
                rt_petstore_sdk::models::PetStatus::Available,
                rt_petstore_sdk::models::PetStatus::Pending,
            ]),
            Some("req-rs-01".to_string()),
        )
        .expect("list_pets failed");
    assert_eq!(pets.len(), 1);
    assert_eq!(pets[0].name, "Rex");
    assert_eq!(pets[0].birth_date.as_deref(), Some("2023-05-14"));

    let mut new_pet = rt_petstore_sdk::models::NewPet::new("Mochi".to_string());
    new_pet.photo_urls = Some(vec!["https://img.example.com/mochi.jpg".to_string()]);
    new_pet.status = Some(rt_petstore_sdk::models::PetStatus::Available);
    let mut cat = rt_petstore_sdk::models::Category::new();
    cat.id = Some(2);
    cat.name = Some("Cats".to_string());
    new_pet.category = Some(cat);
    let created = pet_api.create_pet(new_pet).expect("create_pet failed");
    assert_eq!(created.id, 42);
    assert_eq!(created.name, "Mochi");

    match pet_api.get_pet_by_id(999) {
        Err(rt_petstore_sdk::apis::ApiError::ResponseError(resp)) => {
            assert_eq!(resp.status, 404);
        }
        other => panic!("expected 404 ResponseError, got {other:?}"),
    }

    let mut order_req = rt_petstore_sdk::models::Order::new();
    order_req.pet_id = Some(42);
    order_req.quantity = Some(2);
    order_req.ship_date = Some("2026-06-15T10:30:00.000Z".to_string());
    order_req.complete = Some(false);
    let order = store_api.place_order(order_req).expect("place_order failed");
    assert_eq!(order.ship_date.as_deref(), Some("2026-06-15T10:30:00.000Z"));
    assert_eq!(order.complete, Some(true));

    // ---- 2. Billing / Invoicing ----
    let bill_cfg = rt_billing_sdk::apis::Configuration::new(&base_url);
    let inv_api = rt_billing_sdk::apis::InvoicesApi::new(&bill_cfg, &transport);

    let page = inv_api
        .list_invoices(
            None,
            Some(25),
            Some(rt_billing_sdk::models::InvoiceStatus::Open),
            None,
        )
        .expect("list_invoices failed");
    assert!(page.page_info.has_more);
    assert_eq!(page.data[0].subtotal.amount_minor, 14700);

    let finalized = inv_api
        .finalize_invoice("inv-new-002".to_string(), "idem-rs-99".to_string())
        .expect("finalize_invoice failed");
    assert_eq!(finalized.status, rt_billing_sdk::models::InvoiceStatus::Open);

    let mut draft = rt_billing_sdk::models::InvoiceDraft::new(
        rt_billing_sdk::models::Currency::EUR,
        "11111111-2222-3333-4444-555555555555".to_string(),
        vec![],
    );
    draft.memo = Some("TRIGGER_422".to_string());
    match inv_api.create_invoice(draft) {
        Err(rt_billing_sdk::apis::ApiError::ResponseError(resp)) => {
            assert_eq!(resp.status, 422);
        }
        other => panic!("expected 422 ResponseError, got {other:?}"),
    }

    // ---- 3. Security Schemes ----
    let mut auth_cfg = rt_auth_sdk::apis::Configuration::new(&base_url);
    auth_cfg.bearer_access_token = Some("jwt-secret-token".to_string());
    auth_cfg.api_keys.insert(
        "apiKeyHeader".to_string(),
        rt_auth_sdk::apis::ApiKey {
            prefix: None,
            key: "hdr-key-999".to_string(),
        },
    );
    auth_cfg.api_keys.insert(
        "apiKeyQuery".to_string(),
        rt_auth_sdk::apis::ApiKey {
            prefix: None,
            key: "qry-key-777".to_string(),
        },
    );
    auth_cfg.basic_auth = Some(("alice".to_string(), Some("s3cr3t".to_string())));

    let secrets_api = rt_auth_sdk::apis::SecretsApi::new(&auth_cfg, &transport);
    let auth_api = rt_auth_sdk::apis::AuthApi::new(&auth_cfg, &transport);
    let sys_api = rt_auth_sdk::apis::SystemApi::new(&auth_cfg, &transport);

    let secrets = secrets_api.list_secrets().expect("list_secrets failed");
    assert_eq!(secrets[0].key, "db_password");

    let mut sec_in = rt_auth_sdk::models::SecretInput::new(
        "stripe_key".to_string(),
        "sk_live_x".to_string(),
    );
    sec_in.ttl_seconds = Some(7200);
    let created_sec = secrets_api
        .create_secret(sec_in)
        .expect("create_secret failed");
    assert_eq!(created_sec.key, "stripe_key");

    let read_sec = secrets_api
        .read_secret("stripe_key".to_string())
        .expect("read_secret failed");
    assert_eq!(read_sec.version, 5);

    let tok = auth_api.issue_token().expect("issue_token failed");
    assert_eq!(tok.access_token, "tok_live_abc123");
    assert_eq!(tok.expires_in, 3600);

    let health = sys_api.health_check().expect("health_check failed");
    assert_eq!(health, "healthy");

    // ---- 4. Formats (Decimal + 422 JSON error entity) ----
    let mut fmt_cfg = rt_formats_sdk::apis::Configuration::new(&base_url);
    fmt_cfg.bearer_access_token = Some("jwt-secret-token".to_string());
    fmt_cfg.api_keys.insert(
        "apiKeyHeader".to_string(),
        rt_formats_sdk::apis::ApiKey {
            prefix: None,
            key: "hdr-key-999".to_string(),
        },
    );
    let transfers_api = rt_formats_sdk::apis::TransfersApi::new(&fmt_cfg, &transport);
    let tr = transfers_api
        .create_transfer(rt_formats_sdk::models::TransferRequest::new(
            "1234.5678".to_string(),
            "11111111-1111-1111-1111-111111111111".to_string(),
            "22222222-2222-2222-2222-222222222222".to_string(),
            "2026-05-01".to_string(),
        ))
        .expect("create_transfer failed");
    assert_eq!(tr.amount, "1234.5678");
    assert_eq!(tr.fee.as_deref(), Some("0.25"));
    assert!(tr.settled_at.is_none());

    match transfers_api.create_transfer(rt_formats_sdk::models::TransferRequest::new(
        "-1.00".to_string(),
        "11111111-1111-1111-1111-111111111111".to_string(),
        "22222222-2222-2222-2222-222222222222".to_string(),
        "2026-05-01".to_string(),
    )) {
        Err(rt_formats_sdk::apis::ApiError::ResponseError(resp)) => {
            assert_eq!(resp.status, 422);
            let entity = resp.entity.expect("expected JSON error entity");
            assert_eq!(entity["code"].as_str(), Some("NEGATIVE_AMOUNT"));
        }
        other => panic!("expected 422 ResponseError, got {other:?}"),
    }
}
"#;

    let runner_dir = base_dir.join("runner");
    if let Err(e) = fs::create_dir_all(runner_dir.join("src"))
        .and_then(|_| fs::create_dir_all(runner_dir.join("tests")))
        .and_then(|_| fs::write(base_dir.join("Cargo.toml"), ws_toml))
        .and_then(|_| fs::write(runner_dir.join("Cargo.toml"), runner_toml))
        .and_then(|_| fs::write(runner_dir.join("src/lib.rs"), ""))
        .and_then(|_| fs::write(runner_dir.join("tests/live_http.rs"), runner_test))
    {
        return RuntimeTestResult {
            suite,
            target: "rust".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e.to_string(),
        };
    }

    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));
    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let _ = server.take_recorded();
    let out = Command::new("cargo")
        .args(["test", "-p", "rt_runner", "--offline", "--", "--nocapture"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .env("MOCK_BASE_URL", server.base_url())
        .output();

    let recorded = server.take_recorded();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match out {
        Ok(o) if o.status.success() => {
            match verify_recorded_requests(&recorded, "req-rs-01", "idem-rs-99") {
                Ok(n) => RuntimeTestResult {
                    suite,
                    target: "rust".to_string(),
                    passed: true,
                    requests_verified: n,
                    elapsed_ms,
                    detail: format!(
                        "{n} live HTTP requests & serde/HttpTransport/auth/ApiError 404/422 verified (-D warnings)"
                    ),
                },
                Err(e) => RuntimeTestResult {
                    suite,
                    target: "rust".to_string(),
                    passed: false,
                    requests_verified: recorded.len(),
                    elapsed_ms,
                    detail: format!("server-side assertion failed: {e}"),
                },
            }
        }
        Ok(o) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            let snippet: String = combined
                .lines()
                .filter(|l| l.contains("error") || l.contains("FAILED") || l.contains("panicked"))
                .take(10)
                .collect::<Vec<_>>()
                .join(" | ");
            let msg = if snippet.is_empty() {
                combined.lines().take(10).collect::<Vec<_>>().join(" | ")
            } else {
                snippet
            };
            RuntimeTestResult {
                suite,
                target: "rust".to_string(),
                passed: false,
                requests_verified: recorded.len(),
                elapsed_ms,
                detail: format!("cargo test failed: {msg}"),
            }
        }
        Err(e) => RuntimeTestResult {
            suite,
            target: "rust".to_string(),
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to launch cargo test: {e}"),
        },
    }
}

fn verify_recorded_requests(
    recorded: &[RecordedRequest],
    expected_req_id: &str,
    expected_idem_key: &str,
) -> Result<usize, String> {
    let find = |method: &str, path: &str| -> Option<&RecordedRequest> {
        recorded
            .iter()
            .find(|r| r.method == method && r.path == path)
    };

    // 1. GET /pets query + header
    let get_pets = find("GET", "/pets").ok_or("missing GET /pets")?;
    if !get_pets.query.contains("limit=10")
        || !get_pets.query.contains("status=available")
        || !get_pets.query.contains("status=pending")
    {
        return Err(format!("GET /pets query mismatch: {}", get_pets.query));
    }
    if get_pets.headers.get("x-request-id").map(String::as_str) != Some(expected_req_id) {
        return Err(format!(
            "GET /pets X-Request-ID mismatch: {:?}",
            get_pets.headers.get("x-request-id")
        ));
    }

    // 2. POST /pets JSON wire body
    let post_pets = find("POST", "/pets").ok_or("missing POST /pets")?;
    let pet_json: Value = serde_json::from_str(&post_pets.body)
        .map_err(|e| format!("POST /pets body not valid JSON: {e}"))?;
    if pet_json["name"].as_str() != Some("Mochi")
        || pet_json["photoUrls"][0].as_str() != Some("https://img.example.com/mochi.jpg")
    {
        return Err(format!("POST /pets body wire keys mismatch: {pet_json}"));
    }

    // 3. POST /store/orders Date ISO-8601 serialization
    let post_order = find("POST", "/store/orders").ok_or("missing POST /store/orders")?;
    let order_json: Value = serde_json::from_str(&post_order.body)
        .map_err(|e| format!("POST /store/orders invalid JSON: {e}"))?;
    let ship_date = order_json["shipDate"].as_str().unwrap_or("");
    if !ship_date.starts_with("2026-06-15T10:30:00") {
        return Err(format!("POST /store/orders shipDate mismatch: {ship_date}"));
    }

    // 4. POST /invoices/inv-new-002/finalize Idempotency-Key header
    let finalize = find("POST", "/invoices/inv-new-002/finalize")
        .ok_or("missing POST /invoices/inv-new-002/finalize")?;
    if finalize.headers.get("idempotency-key").map(String::as_str) != Some(expected_idem_key) {
        return Err(format!(
            "finalize Idempotency-Key mismatch: {:?}",
            finalize.headers.get("idempotency-key")
        ));
    }

    // 5. Auth: Bearer + X-API-Key + query api_key + Basic
    let post_sec = find("POST", "/secrets").ok_or("missing POST /secrets")?;
    if post_sec.headers.get("authorization").map(String::as_str) != Some("Bearer jwt-secret-token")
        || post_sec.headers.get("x-api-key").map(String::as_str) != Some("hdr-key-999")
    {
        return Err(format!(
            "POST /secrets auth headers mismatch: {:?}",
            post_sec.headers
        ));
    }
    let sec_body: Value = serde_json::from_str(&post_sec.body)
        .map_err(|e| format!("POST /secrets invalid JSON: {e}"))?;
    if sec_body["ttlSeconds"].as_i64() != Some(7200) {
        return Err(format!(
            "POST /secrets wire key ttlSeconds mismatch: {sec_body}"
        ));
    }

    let get_sec = find("GET", "/secrets/stripe_key").ok_or("missing GET /secrets/stripe_key")?;
    if !get_sec.query.contains("api_key=qry-key-777") {
        return Err(format!(
            "GET /secrets/stripe_key query auth mismatch: {}",
            get_sec.query
        ));
    }

    let token_req = find("POST", "/auth/token").ok_or("missing POST /auth/token")?;
    if token_req.headers.get("authorization").map(String::as_str) != Some("Basic YWxpY2U6czNjcjN0")
    {
        return Err(format!(
            "POST /auth/token Basic auth mismatch: {:?}",
            token_req.headers.get("authorization")
        ));
    }

    Ok(recorded.len())
}

/// Live end-to-end wire interoperability proof:
/// 1. Generates Petstore (`01_petstore_crud.yaml`) for `rust-axum` (server), `typescript-fetch` (client),
///    and `python` (client).
/// 2. Compiles and starts a real `rust-axum` server binary implementing the generated `PetApi` + `StoreApi`
///    traits with an in-memory store on `127.0.0.1:0`.
/// 3. Drives the live generated Rust server from BOTH the generated TypeScript-Fetch client (Node) AND
///    the generated Python client (Python 3), asserting cross-language state persistence, query/path/header/
///    JSON/date serialization, and HTTP 200/201/204/404 responses end-to-end.
fn run_rust_axum_client_server_interop_live(tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-server<->clients".to_string();
    let target_label = "rust-axum<->ts+py".to_string();
    let base_dir = tmp_root.join("interop-axum-ts-py");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let axum_dir = base_dir.join("axum_petstore");
    let ts_src = base_dir.join("ts-src");
    let ts_dist = base_dir.join("ts-dist");
    let py_dir = base_dir.join("py-client");

    let axum_opts = GeneratorOptions {
        package_name: Some("rt_axum_petstore".to_string()),
        ..GeneratorOptions::default()
    };
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::RustAxum,
        &axum_opts,
        &axum_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &default_opts,
            &ts_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&ts_src, &ts_dist, tsc))
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Python,
            &default_opts,
            &py_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    // Build a real server binary implementing the generated `PetApi` & `StoreApi` traits.
    let ws_toml = r#"[workspace]
resolver = "2"
members = [
    "axum_petstore",
    "server_bin",
]
"#;
    let srv_toml = r#"[package]
name = "rt_axum_server_bin"
version = "0.1.0"
edition = "2021"

[dependencies]
rt_axum_petstore = { path = "../axum_petstore" }
"#;
    let srv_main = r#"#![forbid(unsafe_code)]

use rt_axum_petstore::apis::pet_api::{
    CreatePetResponse, DeletePetPathParams, DeletePetQueryParams, DeletePetResponse,
    GetPetByIdPathParams, GetPetByIdResponse, ListPetsHeaderParams, ListPetsQueryParams,
    ListPetsResponse, PetApi, ReplacePetPathParams, ReplacePetResponse,
    UpdatePetStatusHeaderParams, UpdatePetStatusPathParams, UpdatePetStatusResponse,
};
use rt_axum_petstore::apis::store_api::{
    GetInventoryResponse, PlaceOrderResponse, StoreApi,
};
use rt_axum_petstore::models::{NewPet, Order, Pet, PetStatus, PetStatusUpdate};
use rt_axum_petstore::server::{Json, Path, Query, ServerError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct StoreState {
    next_pet_id: i64,
    next_order_id: i64,
    pets: BTreeMap<i64, Pet>,
    orders: BTreeMap<i64, Order>,
}

#[derive(Default)]
struct PetstoreServer {
    state: Mutex<StoreState>,
}

impl PetApi for PetstoreServer {
    fn list_pets(
        &self,
        query: Query<ListPetsQueryParams>,
        _headers: ListPetsHeaderParams,
    ) -> Result<ListPetsResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut out: Vec<Pet> = guard
            .pets
            .values()
            .filter(|pet| match &query.0.status {
                Some(statuses) if !statuses.is_empty() => pet
                    .status
                    .as_ref()
                    .is_some_and(|st| statuses.contains(st)),
                _ => true,
            })
            .cloned()
            .collect();
        if let Some(lim) = query.0.limit {
            if lim >= 0 {
                out.truncate(lim as usize);
            }
        }
        Ok(ListPetsResponse::Status200(out))
    }

    fn create_pet(&self, body: Json<NewPet>) -> Result<CreatePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_pet_id += 1;
        let id = guard.next_pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        pet.birth_date = Some("2024-02-01".to_string());
        guard.pets.insert(id, pet.clone());
        Ok(CreatePetResponse::Status201(pet))
    }

    fn get_pet_by_id(
        &self,
        path: Path<GetPetByIdPathParams>,
    ) -> Result<GetPetByIdResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        match guard.pets.get(&path.0.pet_id) {
            Some(p) => Ok(GetPetByIdResponse::Status200(p.clone())),
            None => Ok(GetPetByIdResponse::Status404),
        }
    }

    fn replace_pet(
        &self,
        path: Path<ReplacePetPathParams>,
        body: Json<NewPet>,
    ) -> Result<ReplacePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let id = path.0.pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(ReplacePetResponse::Status200(pet))
    }

    fn delete_pet(
        &self,
        path: Path<DeletePetPathParams>,
        _query: Query<DeletePetQueryParams>,
    ) -> Result<DeletePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.pets.remove(&path.0.pet_id);
        Ok(DeletePetResponse::Status204)
    }

    fn update_pet_status(
        &self,
        path: Path<UpdatePetStatusPathParams>,
        headers: UpdatePetStatusHeaderParams,
        body: Json<PetStatusUpdate>,
    ) -> Result<UpdatePetStatusResponse, ServerError> {
        if headers.if_match.is_empty() {
            return Err(ServerError::bad_request("missing If-Match header"));
        }
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let Some(pet) = guard.pets.get_mut(&path.0.pet_id) else {
            return Err(ServerError::not_found("pet not found"));
        };
        pet.status = Some(body.0.status);
        Ok(UpdatePetStatusResponse::Status200(pet.clone()))
    }
}

impl StoreApi for PetstoreServer {
    fn get_inventory(&self) -> Result<GetInventoryResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut counts: BTreeMap<String, i32> = BTreeMap::new();
        for pet in guard.pets.values() {
            let key = pet
                .status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            *counts.entry(key).or_insert(0) += 1;
        }
        Ok(GetInventoryResponse::Status200(counts))
    }

    fn place_order(&self, body: Json<Order>) -> Result<PlaceOrderResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_order_id += 1;
        let id = body.0.id.unwrap_or(100 + guard.next_order_id);
        let mut order = body.0;
        order.id = Some(id);
        guard.orders.insert(id, order.clone());
        Ok(PlaceOrderResponse::Status200(order))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Arc::new(PetstoreServer::default());
    let app = rt_axum_petstore::router::new(server);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    println!("PORT={port}");
    std::io::stdout().flush()?;
    rt_axum_petstore::server::serve(listener, app)?;
    Ok(())
}
"#;

    let srv_dir = base_dir.join("server_bin");
    if let Err(e) = fs::create_dir_all(srv_dir.join("src"))
        .and_then(|_| fs::write(base_dir.join("Cargo.toml"), ws_toml))
        .and_then(|_| fs::write(srv_dir.join("Cargo.toml"), srv_toml))
        .and_then(|_| fs::write(srv_dir.join("src/main.rs"), srv_main))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write axum server binary: {e}"),
        };
    }

    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));
    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let build = Command::new("cargo")
        .args(["build", "-p", "rt_axum_server_bin", "--offline"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .output();
    match build {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let snippet: String = err
                .lines()
                .filter(|l| l.contains("error") || l.contains("-->"))
                .take(10)
                .collect::<Vec<_>>()
                .join(" | ");
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("rust-axum server build failed: {snippet}"),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("cargo build failed: {e}"),
            };
        }
    }

    let server_exe = abs_target.join("debug/rt_axum_server_bin");
    let mut child = match Command::new(&server_exe)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn rust-axum server: {e}"),
            };
        }
    };

    let port = {
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: "no stdout from rust-axum server".to_string(),
            };
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    };

    let Some(port) = port else {
        let _ = child.kill();
        let _ = child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "rust-axum server did not report bound PORT".to_string(),
        };
    };

    let base_url = format!("http://127.0.0.1:{port}");

    // Client 1: Generated TypeScript-Fetch client hitting live generated rust-axum server (6 requests)
    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const distDir = path.resolve(process.argv[3]);

async function main() {
  const sdk = require(distDir);
  const cfg = new sdk.Configuration({ basePath: baseUrl });
  const petApi = new sdk.PetApi(cfg);
  const storeApi = new sdk.StoreApi(cfg);

  // 1. POST /pets
  const created = await petApi.createPet({
    newPet: {
      name: 'Mochi',
      photoUrls: ['https://img.example.com/mochi.jpg'],
      status: sdk.PetStatus.Available,
      category: { id: 7, name: 'Cats' },
    },
  });
  assert.equal(created.id, 1);
  assert.equal(created.name, 'Mochi');
  assert.equal(created.status, sdk.PetStatus.Available);

  // 2. GET /pets?limit=10&status=available&status=pending + X-Request-ID header
  const listed = await petApi.listPets({
    limit: 10,
    status: [sdk.PetStatus.Available, sdk.PetStatus.Pending],
    xRequestID: 'interop-ts-01',
  });
  assert.equal(listed.length, 1);
  assert.equal(listed[0].name, 'Mochi');

  // 3. GET /pets/1
  const fetched = await petApi.getPetById({ petId: 1 });
  assert.equal(fetched.id, 1);
  assert.equal(fetched.category.name, 'Cats');

  // 4. PATCH /pets/1 (header If-Match + JSON body)
  const patched = await petApi.updatePetStatus({
    petId: 1,
    ifMatch: '"etag-v1"',
    petStatusUpdate: { status: sdk.PetStatus.Pending, reason: 'vet check' },
  });
  assert.equal(patched.status, sdk.PetStatus.Pending);

  // 5. POST /store/orders (Date ISO-8601 round-trip)
  const order = await storeApi.placeOrder({
    order: {
      id: 101,
      petId: 1,
      quantity: 2,
      shipDate: new Date('2026-07-20T09:15:00Z'),
      status: sdk.OrderStatusEnum.Placed,
    },
  });
  assert.equal(order.id, 101);
  assert.equal(order.quantity, 2);
  assert.ok(order.shipDate instanceof Date);
  assert.equal(order.shipDate.toISOString().slice(0, 10), '2026-07-20');

  // 6. GET /store/inventory (Map<string, number> response)
  const inventory = await storeApi.getInventory();
  assert.equal(inventory.pending, 1);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("ts_client_driver.cjs");
    let _ = fs::write(&ts_driver_path, ts_driver);

    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&base_url)
        .arg(&ts_dist)
        .output();

    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node ts client: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "ts-fetch client <-> rust-axum server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        let _ = child.kill();
        let _ = child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Client 2: Generated Python client hitting the EXACT SAME live rust-axum server (6 requests)
    let py_driver = r#"
import sys
base_url = sys.argv[1]
py_root = sys.argv[2]
sys.path.insert(0, py_root)

from openapi_client import ApiClient, ApiException, Configuration, PetApi, StoreApi
from openapi_client.models.new_pet import NewPet
from openapi_client.models.pet_status import PetStatus

cfg = Configuration(host=base_url)
client = ApiClient(cfg)
pet_api = PetApi(client)
store_api = StoreApi(client)

# 7. Read pet #1 created & patched by TypeScript client!
mochi = pet_api.get_pet_by_id(pet_id=1)
assert mochi.id == 1 and mochi.name == "Mochi", f"unexpected mochi: {mochi}"
assert mochi.status == PetStatus.PENDING, f"expected PENDING from TS PATCH, got {mochi.status}"

# 8. Create pet #2 from Python client
kuma = pet_api.create_pet(
    new_pet=NewPet(
        name="Kuma",
        photo_urls=["https://img.example.com/kuma.png"],
        status=PetStatus.AVAILABLE,
    )
)
assert kuma.id == 2 and kuma.name == "Kuma", f"unexpected kuma: {kuma}"

# 9. Query filter status=available returns ONLY Kuma (Mochi is pending)
avail = pet_api.list_pets(status=[PetStatus.AVAILABLE], x_request_id="interop-py-02")
assert len(avail) == 1 and avail[0].name == "Kuma", f"unexpected filter result: {avail}"

# 10. PUT /pets/2 replace_pet
replaced = pet_api.replace_pet(
    pet_id=2,
    new_pet=NewPet(
        name="Kuma Prime",
        photo_urls=["https://img.example.com/kuma2.png"],
        status=PetStatus.SOLD,
    ),
)
assert replaced.name == "Kuma Prime" and replaced.status == PetStatus.SOLD

# 11. DELETE /pets/2?hard=true
pet_api.delete_pet(pet_id=2, hard=True)

# 12. Verify 404 after delete
got_404 = False
try:
    pet_api.get_pet_by_id(pet_id=2)
except ApiException as exc:
    assert exc.status == 404, f"expected 404, got {exc.status}"
    got_404 = True
assert got_404, "expected 404 after deleting pet #2"
"#;
    let py_driver_path = base_dir.join("py_client_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);

    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&base_url)
        .arg(&py_dir)
        .output();

    let _ = child.kill();
    let _ = child.wait();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match py_out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 12,
            elapsed_ms,
            detail: "12 live cross-language requests verified: generated rust-axum server <-> generated typescript-fetch + python clients (POST/GET/PATCH/PUT/DELETE/404, shared state)".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!(
                "python client <-> rust-axum server failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!("failed to run python3 client: {e}"),
        },
    }
}

/// Boot the built-in `openapi-generator-rs mock` server on `01_petstore_crud.yaml` AND
/// `02_billing_invoicing.json`, then drive our generated `typescript-fetch` (plus
/// `typescript-tanstack-query` hooks), `python`, and `rust` SDKs directly against the
/// auto-synthesized OpenAPI endpoints — proving 100% round-trip contract compatibility!
fn run_builtin_mock_sdk_roundtrip_live(tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore+billing-auto-mock".to_string();
    let target_label = "mock<->ts+py+rs".to_string();
    let base_dir = tmp_root.join("builtin-mock-e2e");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("create_dir_all failed: {e}"),
        };
    }

    let petstore_path = PathBuf::from("parity/fixtures/01_petstore_crud.yaml");
    let billing_path = PathBuf::from("parity/fixtures/02_billing_invoicing.json");

    let pet_engine = match MockEngine::from_path(&petstore_path, &LoadOptions::default()) {
        Ok(e) => e,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("petstore MockEngine failed: {e}"),
            };
        }
    };
    let bill_engine = match MockEngine::from_path(&billing_path, &LoadOptions::default()) {
        Ok(e) => e,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("billing MockEngine failed: {e}"),
            };
        }
    };

    let pet_mock = match MockServerHandle::spawn(pet_engine, "127.0.0.1", 0, true) {
        Ok(s) => s,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("spawn petstore mock server failed: {e}"),
            };
        }
    };
    let bill_mock = match MockServerHandle::spawn(bill_engine, "127.0.0.1", 0, true) {
        Ok(s) => s,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("spawn billing mock server failed: {e}"),
            };
        }
    };

    let pet_url = pet_mock.base_url();
    let bill_url = bill_mock.base_url();
    let opts = GeneratorOptions::default();

    // 1. Generate & compile TypeScript-Fetch (Petstore + Billing) + TanStack Query (Petstore)
    let ts_pet_src = base_dir.join("ts-pet-src");
    let ts_pet_dist = base_dir.join("ts-pet-dist");
    let ts_bill_src = base_dir.join("ts-bill-src");
    let ts_bill_dist = base_dir.join("ts-bill-dist");
    let ts_tq_src = base_dir.join("ts-tq-src");
    let ts_tq_dist = base_dir.join("ts-tq-dist");
    for (rel, tgt, src, dist) in [
        (
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &ts_pet_src,
            &ts_pet_dist,
        ),
        (
            "fixtures/02_billing_invoicing.json",
            Target::TypescriptFetch,
            &ts_bill_src,
            &ts_bill_dist,
        ),
        (
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptTanstackQuery,
            &ts_tq_src,
            &ts_tq_dist,
        ),
    ] {
        if let Err(e) = generate_fixture_sdk(rel, tgt, &opts, src)
            .and_then(|_| compile_ts_to_cjs(src, dist, tsc))
        {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("prepare TS SDK ({tgt}) failed: {e}"),
            };
        }
    }

    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const petUrl = process.argv[2];
const billUrl = process.argv[3];
const petDist = path.resolve(process.argv[4]);
const billDist = path.resolve(process.argv[5]);
const tqDist = path.resolve(process.argv[6]);

async function main() {
  const petSdk = require(petDist);
  const billSdk = require(billDist);
  const tqSdk = require(tqDist);

  const petApi = new petSdk.PetApi(new petSdk.Configuration({ basePath: petUrl }));
  const storeApi = new petSdk.StoreApi(new petSdk.Configuration({ basePath: petUrl }));
  const invApi = new billSdk.InvoicesApi(new billSdk.Configuration({ basePath: billUrl }));

  // 1. GET /pets (auto-synthesized array of Pets)
  const pets = await petApi.listPets({ limit: 5 });
  assert.ok(Array.isArray(pets) && pets.length >= 1);
  assert.equal(typeof pets[0].id, 'number');
  assert.equal(typeof pets[0].name, 'string');

  // 2. POST /pets (echoes name + returns valid Pet)
  const created = await petApi.createPet({
    newPet: {
      name: 'AutoMockPet',
      photoUrls: ['https://example.com/p.png'],
      status: petSdk.PetStatus.Available,
    },
  });
  assert.equal(created.name, 'AutoMockPet');
  assert.equal(typeof created.id, 'number');

  // 3. GET /pets/42 (echoes path param 42 into id)
  const pet42 = await petApi.getPetById({ petId: 42 });
  assert.equal(pet42.id, 42);

  // 4. Prefer: code=404 forces HTTP 404 ResponseError
  let got404 = false;
  try {
    await petApi.getPetById({ petId: 42 }, { headers: { Prefer: 'code=404' } });
  } catch (e) {
    assert.equal(e.response.status, 404);
    got404 = true;
  }
  assert.ok(got404, 'expected Prefer: code=404 to produce HTTP 404');

  // 5. POST /store/orders (validates ISO Date deserialization)
  const order = await storeApi.placeOrder({
    order: { id: 10, petId: 42, quantity: 1, shipDate: new Date('2026-06-15T10:30:00Z'), status: petSdk.OrderStatusEnum.Placed },
  });
  assert.equal(order.petId, 42);
  assert.ok(order.shipDate instanceof Date);

  // 6. Billing GET /invoices (nested Customer + Money + PageInfo)
  const invPage = await invApi.listInvoices({ pageSize: 10 });
  assert.ok(Array.isArray(invPage.data) && invPage.data.length >= 1);
  assert.equal(typeof invPage.data[0].total.amountMinor, 'number');
  assert.equal(typeof invPage.pageInfo.hasMore, 'boolean');

  // 7. Billing POST /invoices/{id}/finalize with required Idempotency-Key
  const finalized = await invApi.finalizeInvoice({
    invoiceId: 'inv-42',
    idempotencyKey: 'idem-abc-123',
  });
  assert.equal(finalized.id, 'inv-42');

  // 8. TanStack Query v5 queryKeys + listPetsQueryOptions live execution!
  const tqPetApi = new tqSdk.PetApi(new tqSdk.Configuration({ basePath: petUrl }));
  const qOpts = tqSdk.listPetsQueryOptions(tqPetApi, { limit: 3 });
  assert.deepEqual(qOpts.queryKey, tqSdk.queryKeys.pet.listPets({ limit: 3 }));
  const tqPets = await qOpts.queryFn({ queryKey: qOpts.queryKey });
  assert.ok(Array.isArray(tqPets) && tqPets.length >= 1);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("mock_ts_driver.cjs");
    let _ = fs::write(&ts_driver_path, ts_driver);
    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&pet_url)
        .arg(&bill_url)
        .arg(&ts_pet_dist)
        .arg(&ts_bill_dist)
        .arg(&ts_tq_dist)
        .output();
    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node mock driver: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "TS SDK <-> mock server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // 2. Generated Python SDK hitting BOTH live auto-mocked servers (6 requests)
    let py_pet_dir = base_dir.join("py-pet");
    let py_bill_dir = base_dir.join("py-bill");
    let py_pet_opts = GeneratorOptions {
        package_name: Some("pet_mock_py".to_string()),
        ..GeneratorOptions::default()
    };
    let py_bill_opts = GeneratorOptions {
        package_name: Some("bill_mock_py".to_string()),
        ..GeneratorOptions::default()
    };
    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::Python,
        &py_pet_opts,
        &py_pet_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/02_billing_invoicing.json",
            Target::Python,
            &py_bill_opts,
            &py_bill_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 8,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("prepare Python SDKs failed: {e}"),
        };
    }

    let py_driver = r#"
import sys, urllib.request, urllib.error

pet_url, bill_url, py_pet_dir, py_bill_dir = sys.argv[1:5]
sys.path.insert(0, py_pet_dir)
sys.path.insert(0, py_bill_dir)

from pet_mock_py import ApiClient as PetClient, Configuration as PetCfg, PetApi
from pet_mock_py.models.new_pet import NewPet
from pet_mock_py.models.pet_status import PetStatus
from bill_mock_py import ApiClient as BillClient, Configuration as BillCfg, InvoicesApi

pet_api = PetApi(PetClient(PetCfg(host=pet_url)))
bill_api = InvoicesApi(BillClient(BillCfg(host=bill_url)))

# 1. GET /pets
pets = pet_api.list_pets(limit=5)
assert len(pets) >= 1 and isinstance(pets[0].id, int)

# 2. POST /pets
created = pet_api.create_pet(new_pet=NewPet(name="PyMockPet", photo_urls=["https://example.com/a.jpg"], status=PetStatus.AVAILABLE))
assert created.name == "PyMockPet"

# 3. GET /pets/77
pet77 = pet_api.get_pet_by_id(pet_id=77)
assert pet77.id == 77

# 4. Billing GET /invoices
page = bill_api.list_invoices(page_size=5)
assert len(page.data) >= 1 and page.data[0].total is not None

# 5. Billing POST /invoices/inv-99/finalize with required Idempotency-Key
fin = bill_api.finalize_invoice(invoice_id="inv-99", idempotency_key="py-idem-1")
assert fin.id == "inv-99"

# 6. Prefer: code=422 forces 422 response from Billing mock
req = urllib.request.Request(f"{bill_url}/invoices", headers={"Prefer": "code=422"})
got_422 = False
try:
    urllib.request.urlopen(req)
except urllib.error.HTTPError as exc:
    assert exc.code == 422, f"expected 422, got {exc.code}"
    got_422 = True
assert got_422
"#;
    let py_driver_path = base_dir.join("mock_py_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);
    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&pet_url)
        .arg(&bill_url)
        .arg(&py_pet_dir)
        .arg(&py_bill_dir)
        .output();
    if let Err(e) = py_out
        .map_err(|e| format!("failed to run python mock driver: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "Python SDK <-> mock server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 8,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // 3. Generated Rust SDKs (Petstore + Billing) hitting BOTH live auto-mocked servers (5 requests)
    let rs_pet_dir = base_dir.join("rs-pet");
    let rs_bill_dir = base_dir.join("rs-bill");
    let rs_pet_opts = GeneratorOptions {
        package_name: Some("pet_mock_rs".to_string()),
        ..GeneratorOptions::default()
    };
    let rs_bill_opts = GeneratorOptions {
        package_name: Some("bill_mock_rs".to_string()),
        ..GeneratorOptions::default()
    };
    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::Rust,
        &rs_pet_opts,
        &rs_pet_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/02_billing_invoicing.json",
            Target::Rust,
            &rs_bill_opts,
            &rs_bill_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 14,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("prepare Rust SDKs failed: {e}"),
        };
    }

    let runner_dir = base_dir.join("rs-mock-runner");
    let _ = fs::create_dir_all(runner_dir.join("src"));
    let _ = fs::create_dir_all(runner_dir.join("tests"));
    let _ = fs::write(runner_dir.join("src/lib.rs"), "");
    let runner_toml = r#"[package]
name = "rs_mock_runner"
version = "0.1.0"
edition = "2021"

[dependencies]
pet_mock_rs = { path = "../rs-pet" }
bill_mock_rs = { path = "../rs-bill" }
"#;
    let _ = fs::write(runner_dir.join("Cargo.toml"), runner_toml);
    let ws_toml =
        "[workspace]\nresolver = \"2\"\nmembers = [\"rs-pet\", \"rs-bill\", \"rs-mock-runner\"]\n";
    let _ = fs::write(base_dir.join("Cargo.toml"), ws_toml);
    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));

    let rs_test = r#"
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

struct TcpTransport;

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn send_http(
    method: &str,
    url: &str,
    query: &[(String, String)],
    headers: &BTreeMap<String, String>,
    body: Option<&[u8]>,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), String> {
    let without_scheme = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported URL scheme: {url}"))?;
    let (host_port, raw_path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/"),
    };
    let mut target = raw_path.to_string();
    if !query.is_empty() {
        target.push('?');
        for (i, (k, v)) in query.iter().enumerate() {
            if i > 0 {
                target.push('&');
            }
            target.push_str(&pct_encode(k));
            target.push('=');
            target.push_str(&pct_encode(v));
        }
    }
    let mut stream = TcpStream::connect(host_port).map_err(|e| format!("connect {host_port}: {e}"))?;
    let mut req_buf = Vec::new();
    req_buf.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    req_buf.extend_from_slice(format!("Host: {host_port}\r\n").as_bytes());
    req_buf.extend_from_slice(b"Connection: close\r\n");
    for (k, v) in headers {
        req_buf.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if let Some(bytes) = body {
        req_buf.extend_from_slice(format!("Content-Length: {}\r\n", bytes.len()).as_bytes());
    }
    req_buf.extend_from_slice(b"\r\n");
    if let Some(bytes) = body {
        req_buf.extend_from_slice(bytes);
    }
    stream.write_all(&req_buf).map_err(|e| format!("write: {e}"))?;
    stream.flush().map_err(|e| format!("flush: {e}"))?;
    let mut raw_resp = Vec::new();
    stream.read_to_end(&mut raw_resp).map_err(|e| format!("read: {e}"))?;
    let split = raw_resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let head = String::from_utf8_lossy(&raw_resp[..split]);
    let resp_body = raw_resp[split + 4..].to_vec();
    let mut lines = head.lines();
    let status_line = lines.next().ok_or_else(|| "missing status line".to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("bad status line: {status_line}"))?
        .parse()
        .map_err(|e| format!("bad status code: {e}"))?;
    let mut resp_headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, resp_headers, resp_body))
}

macro_rules! impl_tcp_transport {
    ($sdk:ident) => {
        impl $sdk::apis::HttpTransport for TcpTransport {
            fn send(
                &self,
                request: $sdk::apis::HttpRequest,
            ) -> Result<$sdk::apis::HttpResponse, String> {
                let (status, headers, body) = send_http(
                    &request.method,
                    &request.url,
                    &request.query,
                    &request.headers,
                    request.body.as_deref(),
                )?;
                Ok($sdk::apis::HttpResponse { status, headers, body })
            }
        }
    };
}

impl_tcp_transport!(pet_mock_rs);
impl_tcp_transport!(bill_mock_rs);

#[test]
fn rust_sdks_roundtrip_against_builtin_openapi_mock_server() {
    let pet_url = std::env::var("PET_MOCK_URL").expect("PET_MOCK_URL");
    let bill_url = std::env::var("BILL_MOCK_URL").expect("BILL_MOCK_URL");
    let transport = TcpTransport;

    let pet_cfg = pet_mock_rs::apis::Configuration::new(&pet_url);
    let pet_api = pet_mock_rs::apis::PetApi::new(&pet_cfg, &transport);

    // 1. GET /pets
    let pets = pet_api.list_pets(Some(5), None, None).expect("list_pets");
    assert!(!pets.is_empty());

    // 2. POST /pets
    let new_pet = pet_mock_rs::models::NewPet {
        name: "RustMockPet".to_string(),
        category: None,
        photo_urls: Some(vec!["https://example.com/rs.png".to_string()]),
        tags: None,
        status: Some(pet_mock_rs::models::PetStatus::Available),
    };
    let created = pet_api.create_pet(new_pet).expect("create_pet");
    assert_eq!(created.name, "RustMockPet");

    // 3. GET /pets/88
    let pet88 = pet_api.get_pet_by_id(88).expect("get_pet_by_id");
    assert_eq!(pet88.id, 88);

    // 4. Billing GET /invoices
    let bill_cfg = bill_mock_rs::apis::Configuration::new(&bill_url);
    let inv_api = bill_mock_rs::apis::InvoicesApi::new(&bill_cfg, &transport);
    let page = inv_api.list_invoices(None, Some(5), None, None).expect("list_invoices");
    assert!(!page.data.is_empty());

    // 5. Billing POST /invoices/{id}/finalize with required Idempotency-Key
    let fin = inv_api
        .finalize_invoice("inv-rs-1".to_string(), "rs-idem-key".to_string())
        .expect("finalize_invoice");
    assert_eq!(fin.id, "inv-rs-1");
}
"#;
    let _ = fs::write(runner_dir.join("tests/mock_e2e.rs"), rs_test);

    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let rs_out = Command::new("cargo")
        .args(["test", "-p", "rs_mock_runner", "--offline"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .env("PET_MOCK_URL", &pet_url)
        .env("BILL_MOCK_URL", &bill_url)
        .output();

    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match rs_out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 19,
            elapsed_ms,
            detail: "19 live requests verified: built-in `openapi-generator-rs mock` (Petstore + Billing) <-> generated typescript-fetch, typescript-tanstack-query, python & rust SDKs (auto-synthesized schemas, required headers, Prefer: code=404/422)".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 14,
            elapsed_ms,
            detail: format!(
                "Rust SDK <-> mock server failed: {}",
                String::from_utf8_lossy(&o.stderr).lines().take(12).collect::<Vec<_>>().join(" | ")
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 14,
            elapsed_ms,
            detail: format!("failed to invoke cargo test for mock runner: {e}"),
        },
    }
}

/// 8th live runtime suite: compiles and runs a real generated `go-server` (Go 1.22+ `net/http`
/// pattern `ServeMux`) binary implementing `PetAPIServicer` + `StoreAPIServicer`, then drives it
/// live over HTTP from BOTH the generated `typescript-fetch` client (Node) AND `python` client!
fn run_go_server_client_server_interop_live(
    tmp_root: &Path,
    tsc: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-go-server<->clients".to_string();
    let target_label = "go-server<->ts+py".to_string();

    if !local_go && docker_go_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `go` nor Docker golang image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-go-server-ts-py");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let go_srv_pkg_dir = base_dir.join("petserver");
    let ts_src = base_dir.join("ts-src");
    let ts_dist = base_dir.join("ts-dist");
    let py_dir = base_dir.join("py-client");

    let mut go_props = BTreeMap::new();
    go_props.insert(
        "moduleName".to_string(),
        "example.com/interop/petserver".to_string(),
    );
    let go_opts = GeneratorOptions {
        package_name: Some("petserver".to_string()),
        additional_properties: go_props,
        ..GeneratorOptions::default()
    };
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::GoServer,
        &go_opts,
        &go_srv_pkg_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &default_opts,
            &ts_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&ts_src, &ts_dist, tsc))
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Python,
            &default_opts,
            &py_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    let go_mod = r#"module example.com/interop/cmd

go 1.22

require example.com/interop/petserver v0.0.0

replace example.com/interop/petserver => ./petserver
"#;

    let go_main = r#"package main

import (
	"context"
	"fmt"
	"net"
	"net/http"
	"os"
	"sort"
	"sync"

	"example.com/interop/petserver"
)

type petstoreImpl struct {
	mu          sync.Mutex
	nextPetID   int64
	nextOrderID int64
	pets        map[int64]petserver.Pet
	orders      map[int64]petserver.Order
}

func newPetstoreImpl() *petstoreImpl {
	return &petstoreImpl{
		pets:   make(map[int64]petserver.Pet),
		orders: make(map[int64]petserver.Order),
	}
}

func (s *petstoreImpl) ListPets(_ context.Context, params petserver.ListPetsParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	ids := make([]int64, 0, len(s.pets))
	for id := range s.pets {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })

	out := make([]petserver.Pet, 0, len(ids))
	for _, id := range ids {
		p := s.pets[id]
		if len(params.Status) > 0 {
			matched := false
			for _, want := range params.Status {
				if p.Status != nil && *p.Status == want {
					matched = true
					break
				}
			}
			if !matched {
				continue
			}
		}
		out = append(out, p)
	}
	if params.Limit != nil && int(*params.Limit) < len(out) {
		out = out[:int(*params.Limit)]
	}
	return petserver.ListPets200Response(out), nil
}

func (s *petstoreImpl) CreatePet(_ context.Context, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.nextPetID++
	id := s.nextPetID
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	photos := body.PhotoUrls
	if photos == nil {
		photos = []string{}
	}
	pet := petserver.Pet{
		Id:        id,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: photos,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[id] = pet
	return petserver.CreatePet201Response(pet), nil
}

func (s *petstoreImpl) GetPetById(_ context.Context, params petserver.GetPetByIdParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	return petserver.GetPetById200Response(pet), nil
}

func (s *petstoreImpl) ReplacePet(_ context.Context, params petserver.ReplacePetParams, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.pets[params.PetId]; !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	pet := petserver.Pet{
		Id:        params.PetId,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: body.PhotoUrls,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[params.PetId] = pet
	return petserver.ReplacePet200Response(pet), nil
}

func (s *petstoreImpl) UpdatePetStatus(_ context.Context, params petserver.UpdatePetStatusParams, body petserver.PetStatusUpdate) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	st := body.Status
	pet.Status = &st
	s.pets[params.PetId] = pet
	return petserver.UpdatePetStatus200Response(pet), nil
}

func (s *petstoreImpl) DeletePet(_ context.Context, params petserver.DeletePetParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.pets[params.PetId]; !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	delete(s.pets, params.PetId)
	return petserver.DeletePet204Response(), nil
}

func (s *petstoreImpl) GetInventory(_ context.Context) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	counts := make(map[string]int32)
	for _, p := range s.pets {
		if p.Status != nil {
			counts[string(*p.Status)]++
		}
	}
	return petserver.GetInventory200Response(counts), nil
}

func (s *petstoreImpl) PlaceOrder(_ context.Context, body petserver.Order) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	id := int64(0)
	if body.Id != nil {
		id = *body.Id
	}
	if id == 0 {
		s.nextOrderID++
		id = s.nextOrderID
	}
	body.Id = &id
	s.orders[id] = body
	return petserver.PlaceOrder200Response(body), nil
}

func main() {
	impl := newPetstoreImpl()
	mux := petserver.NewRouter(
		petserver.NewPetAPIController(impl),
		petserver.NewStoreAPIController(impl),
	)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		fmt.Fprintf(os.Stderr, "listen failed: %v\n", err)
		os.Exit(1)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	fmt.Printf("PORT=%d\n", port)
	_ = os.Stdout.Sync()
	if err := http.Serve(ln, mux); err != nil {
		fmt.Fprintf(os.Stderr, "serve failed: %v\n", err)
		os.Exit(1)
	}
}
"#;

    if let Err(e) = fs::write(base_dir.join("go.mod"), go_mod)
        .and_then(|_| fs::write(base_dir.join("main.go"), go_main))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write Go server harness: {e}"),
        };
    }

    let bin_name = if cfg!(windows) {
        "go_petstore_server.exe"
    } else {
        "go_petstore_server"
    };
    let bin_path = base_dir.join(bin_name);
    let build_out = if local_go {
        Command::new("go")
            .args(["build", "-o", bin_name, "."])
            .current_dir(&base_dir)
            .env("CGO_ENABLED", "0")
            .output()
    } else {
        let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
        let abs_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| base_dir.clone());
        let uid_gid = crate::current_uid_gid();
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                &uid_gid,
                "-e",
                "CGO_ENABLED=0",
                "-e",
                "GOCACHE=/tmp/go-build",
                "-e",
                "GOPATH=/tmp/go",
                "-v",
                &format!("{}:/work", abs_dir.display()),
                "-w",
                "/work",
                img,
                "go",
                "build",
                "-o",
                "/work/go_petstore_server",
                ".",
            ])
            .output()
    };

    if let Err(e) = build_out
        .map_err(|e| format!("failed to build go-server binary: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "go-server build failed: {}",
                    String::from_utf8_lossy(&o.stderr)
                        .lines()
                        .take(10)
                        .collect::<Vec<_>>()
                        .join(" | ")
                ))
            }
        })
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Spawn the compiled live Go 1.22 net/http server binary on 127.0.0.1:0
    let mut child = match Command::new(&bin_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn go-server binary: {e}"),
            };
        }
    };

    let mut bound_port: Option<u16> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() {
            if let Some(p_str) = line.trim().strip_prefix("PORT=") {
                bound_port = p_str.parse::<u16>().ok();
            }
        }
    }

    let Some(port) = bound_port else {
        let _ = child.kill();
        let _ = child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "go-server did not report bound PORT".to_string(),
        };
    };

    let base_url = format!("http://127.0.0.1:{port}");

    // Client 1: Generated TypeScript-Fetch client hitting live generated Go 1.22 server (6 requests)
    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const distDir = path.resolve(process.argv[3]);

async function main() {
  const sdk = require(distDir);
  const cfg = new sdk.Configuration({ basePath: baseUrl });
  const petApi = new sdk.PetApi(cfg);
  const storeApi = new sdk.StoreApi(cfg);

  // 1. POST /pets
  const created = await petApi.createPet({
    newPet: {
      name: 'Gopher',
      photoUrls: ['https://img.example.com/gopher.png'],
      status: sdk.PetStatus.Available,
      category: { id: 3, name: 'Rodents' },
    },
  });
  assert.equal(created.id, 1);
  assert.equal(created.name, 'Gopher');
  assert.equal(created.status, sdk.PetStatus.Available);

  // 2. GET /pets?limit=5&status=available&status=pending + X-Request-ID
  const listed = await petApi.listPets({
    limit: 5,
    status: [sdk.PetStatus.Available, sdk.PetStatus.Pending],
    xRequestID: 'go-srv-ts-01',
  });
  assert.equal(listed.length, 1);
  assert.equal(listed[0].name, 'Gopher');

  // 3. GET /pets/1 (Go 1.22 ServeMux {petId} path value)
  const fetched = await petApi.getPetById({ petId: 1 });
  assert.equal(fetched.id, 1);
  assert.equal(fetched.category.name, 'Rodents');

  // 4. PATCH /pets/1
  const patched = await petApi.updatePetStatus({
    petId: 1,
    ifMatch: '"etag-go-1"',
    petStatusUpdate: { status: sdk.PetStatus.Pending, reason: 'checkup' },
  });
  assert.equal(patched.status, sdk.PetStatus.Pending);

  // 5. POST /store/orders
  const order = await storeApi.placeOrder({
    order: {
      id: 202,
      petId: 1,
      quantity: 3,
      shipDate: new Date('2026-08-15T12:00:00Z'),
      status: sdk.OrderStatusEnum.Placed,
    },
  });
  assert.equal(order.id, 202);
  assert.equal(order.quantity, 3);
  assert.ok(order.shipDate instanceof Date);

  // 6. GET /store/inventory
  const inventory = await storeApi.getInventory();
  assert.equal(inventory.pending, 1);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("ts_go_srv_driver.cjs");
    let _ = fs::write(&ts_driver_path, ts_driver);

    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&base_url)
        .arg(&ts_dist)
        .output();

    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node ts client: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "ts-fetch client <-> go-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        let _ = child.kill();
        let _ = child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Client 2: Generated Python client hitting the EXACT SAME live Go 1.22 server (6 requests)
    let py_driver = r#"
import sys
base_url = sys.argv[1]
py_root = sys.argv[2]
sys.path.insert(0, py_root)

from openapi_client import ApiClient, ApiException, Configuration, PetApi
from openapi_client.models.new_pet import NewPet
from openapi_client.models.pet_status import PetStatus

cfg = Configuration(host=base_url)
pet_api = PetApi(ApiClient(cfg))

# 7. Read pet #1 created & patched by TypeScript client
gopher = pet_api.get_pet_by_id(pet_id=1)
assert gopher.id == 1 and gopher.name == "Gopher"
assert gopher.status == PetStatus.PENDING

# 8. Create pet #2 from Python client
ferris = pet_api.create_pet(
    new_pet=NewPet(
        name="Ferris",
        photo_urls=["https://img.example.com/ferris.png"],
        status=PetStatus.AVAILABLE,
    )
)
assert ferris.id == 2 and ferris.name == "Ferris"

# 9. Filter status=available returns only Ferris
avail = pet_api.list_pets(status=[PetStatus.AVAILABLE], x_request_id="go-srv-py-02")
assert len(avail) == 1 and avail[0].name == "Ferris"

# 10. PUT /pets/2 replace_pet
replaced = pet_api.replace_pet(
    pet_id=2,
    new_pet=NewPet(
        name="Ferris Prime",
        photo_urls=["https://img.example.com/ferris2.png"],
        status=PetStatus.SOLD,
    ),
)
assert replaced.name == "Ferris Prime" and replaced.status == PetStatus.SOLD

# 11. DELETE /pets/2?hard=true
pet_api.delete_pet(pet_id=2, hard=True)

# 12. Verify typed 404 JSON error after delete
got_404 = False
try:
    pet_api.get_pet_by_id(pet_id=2)
except ApiException as exc:
    assert exc.status == 404, f"expected 404, got {exc.status}"
    got_404 = True
assert got_404, "expected 404 after deleting pet #2"
"#;
    let py_driver_path = base_dir.join("py_go_srv_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);

    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&base_url)
        .arg(&py_dir)
        .output();

    let _ = child.kill();
    let _ = child.wait();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match py_out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 12,
            elapsed_ms,
            detail: "12 live cross-language requests verified: generated Go 1.22 net/http go-server <-> generated typescript-fetch + python clients (ServeMux {petId}, POST/GET/PATCH/PUT/DELETE/404, shared state)".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!(
                "python client <-> go-server failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!("failed to run python3 client against go-server: {e}"),
        },
    }
}

/// Suite 9: Compiles & boots a LIVE generated `java-server` (JDK 21
/// `com.sun.net.httpserver.HttpServer` with virtual threads) implementing `PetApiService` and
/// `StoreApiService` on ephemeral `127.0.0.1:0`, then drives it LIVE over real HTTP from
/// generated `typescript-fetch` (Node), `python-httpx` (async Python 3), and `go` clients sharing
/// live in-memory server state!
fn run_java_server_client_server_interop_live(
    tmp_root: &Path,
    tsc: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
    local_javac: bool,
    docker_java_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-java-server<->clients".to_string();
    let target_label = "java-server<->ts+py-httpx+go".to_string();

    if !local_javac && docker_java_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `javac`/`java` nor Docker Java 21 image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-java-server-multi");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let java_srv_dir = base_dir.join("java-server");
    let ts_src = base_dir.join("ts-src");
    let ts_dist = base_dir.join("ts-dist");
    let py_httpx_dir = base_dir.join("py-httpx-client");
    let go_client_dir = base_dir.join("go-client");

    let java_opts = GeneratorOptions {
        package_name: Some("org.interop.petserver".to_string()),
        ..GeneratorOptions::default()
    };
    let mut go_props = BTreeMap::new();
    go_props.insert(
        "moduleName".to_string(),
        "example.com/javainterop/petclient".to_string(),
    );
    let go_opts = GeneratorOptions {
        package_name: Some("petclient".to_string()),
        additional_properties: go_props,
        ..GeneratorOptions::default()
    };
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::JavaServer,
        &java_opts,
        &java_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &default_opts,
            &ts_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&ts_src, &ts_dist, tsc))
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::PythonHttpx,
            &default_opts,
            &py_httpx_dir,
        )
    })
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Go,
            &go_opts,
            &go_client_dir.join("petclient"),
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    let java_main = r#"package org.interop.petserver;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.UUID;
import org.interop.petserver.api.PetApiController;
import org.interop.petserver.api.PetApiService;
import org.interop.petserver.api.StoreApiController;
import org.interop.petserver.api.StoreApiService;
import org.interop.petserver.model.NewPet;
import org.interop.petserver.model.Order;
import org.interop.petserver.model.Pet;
import org.interop.petserver.model.PetStatus;
import org.interop.petserver.model.PetStatusUpdate;

public final class Main {
    private static final class InMemoryPetstore implements PetApiService, StoreApiService {
        private long nextPetId = 0;
        private long nextOrderId = 0;
        private final Map<Long, Pet> pets = new TreeMap<>();
        private final Map<Long, Order> orders = new TreeMap<>();

        @Override
        public synchronized ServerResponse<List<Pet>> listPets(
                Integer limit, List<PetStatus> status, UUID xRequestId, ServerRequest request) {
            List<Pet> out = new ArrayList<>();
            for (Pet p : this.pets.values()) {
                if (status != null && !status.isEmpty()) {
                    if (p.status() == null || !status.contains(p.status())) {
                        continue;
                    }
                }
                out.add(p);
            }
            if (limit != null && limit < out.size()) {
                out = new ArrayList<>(out.subList(0, Math.max(0, limit)));
            }
            return ServerResponse.ok(out);
        }

        @Override
        public synchronized ServerResponse<Pet> createPet(NewPet newPet, ServerRequest request) {
            long id = ++this.nextPetId;
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), id, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(id, pet);
            return ServerResponse.created(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> getPetById(Long petId, ServerRequest request) {
            Pet pet = this.pets.get(petId);
            if (pet == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> replacePet(Long petId, NewPet newPet, ServerRequest request) {
            if (!this.pets.containsKey(petId)) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), petId, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(petId, pet);
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> updatePetStatus(
                Long petId, String ifMatch, PetStatusUpdate body, ServerRequest request) {
            Pet existing = this.pets.get(petId);
            if (existing == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            Pet updated = new Pet(
                existing.birthDate(),
                existing.category(),
                existing.id(),
                existing.name(),
                existing.photoUrls(),
                body.status(),
                existing.tags(),
                existing.weightKg()
            );
            this.pets.put(petId, updated);
            return ServerResponse.ok(updated);
        }

        @Override
        public synchronized ServerResponse<Void> deletePet(Long petId, Boolean hard, ServerRequest request) {
            if (this.pets.remove(petId) == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.noContent();
        }

        @Override
        public synchronized ServerResponse<Map<String, Integer>> getInventory(ServerRequest request) {
            Map<String, Integer> counts = new LinkedHashMap<>();
            for (Pet p : this.pets.values()) {
                if (p.status() != null) {
                    String k = p.status().getValue();
                    counts.put(k, counts.getOrDefault(k, 0) + 1);
                }
            }
            return ServerResponse.ok(counts);
        }

        @Override
        public synchronized ServerResponse<Order> placeOrder(Order order, ServerRequest request) {
            long id = (order.id() != null && order.id() != 0) ? order.id() : ++this.nextOrderId;
            Order saved = new Order(
                order.complete() != null ? order.complete() : Boolean.TRUE,
                id,
                order.petId(),
                order.quantity(),
                order.shipDate(),
                order.status()
            );
            this.orders.put(id, saved);
            return ServerResponse.ok(saved);
        }
    }

    public static void main(String[] args) throws Exception {
        InMemoryPetstore impl = new InMemoryPetstore();
        ApiRouter router = new ApiRouter(
            new PetApiController(impl),
            new StoreApiController(impl)
        );
        ApiServer server = ApiServer.create("127.0.0.1", 0, router);
        server.start();
        System.out.println("PORT=" + server.port());
        System.out.flush();
        Thread.sleep(600_000L);
    }
}
"#;

    let main_java_path = java_srv_dir.join("src/main/java/org/interop/petserver/Main.java");
    if let Err(e) = fs::write(&main_java_path, java_main) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write Java server Main.java: {e}"),
        };
    }

    let classes_dir = java_srv_dir.join("classes");
    let _ = fs::create_dir_all(&classes_dir);

    let compile_res = if local_javac {
        let mut java_files = Vec::new();
        let mut stack = vec![java_srv_dir.join("src")];
        while let Some(d) = stack.pop() {
            if let Ok(rd) = fs::read_dir(&d) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().and_then(|s| s.to_str()) == Some("java") {
                        java_files.push(p);
                    }
                }
            }
        }
        java_files.sort();
        Command::new("javac")
            .args(["-d"])
            .arg(&classes_dir)
            .args(&java_files)
            .output()
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_dir = fs::canonicalize(&java_srv_dir).unwrap_or_else(|_| java_srv_dir.clone());
        let uid_gid = crate::current_uid_gid();
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                &uid_gid,
                "-v",
                &format!("{}:/work", abs_dir.display()),
                img,
                "sh",
                "-c",
                "find /work/src -name '*.java' | sort > /tmp/jsrc.txt && javac -d /work/classes @/tmp/jsrc.txt",
            ])
            .output()
    };

    if let Err(e) = compile_res
        .map_err(|e| format!("failed to invoke javac for java-server: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "java-server javac failed: {}",
                    String::from_utf8_lossy(&o.stderr)
                        .lines()
                        .take(10)
                        .collect::<Vec<_>>()
                        .join(" | ")
                ))
            }
        })
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    let docker_container_name = format!("oapi-java-srv-interop-{}", std::process::id());
    let mut child = if local_javac {
        match Command::new("java")
            .args(["-cp"])
            .arg(&classes_dir)
            .arg("org.interop.petserver.Main")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn java server: {e}"),
                };
            }
        }
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_dir = fs::canonicalize(&java_srv_dir).unwrap_or_else(|_| java_srv_dir.clone());
        match Command::new("docker")
            .args([
                "run",
                "--rm",
                "--name",
                &docker_container_name,
                "--network",
                "host",
                "-v",
                &format!("{}:/work:ro", abs_dir.display()),
                img,
                "java",
                "-cp",
                "/work/classes",
                "org.interop.petserver.Main",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn docker java server: {e}"),
                };
            }
        }
    };

    let stop_server = |child: &mut std::process::Child| {
        if !local_javac {
            let _ = Command::new("docker")
                .args(["rm", "-f", &docker_container_name])
                .output();
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    let mut bound_port: Option<u16> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() {
            if let Some(p_str) = line.trim().strip_prefix("PORT=") {
                bound_port = p_str.parse::<u16>().ok();
            }
        }
    }

    let Some(port) = bound_port else {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "java-server did not emit PORT=<n> on startup".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    // Client 1: Generated TypeScript-fetch client hitting LIVE JDK 21 java-server (6 requests)
    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const tsDist = path.resolve(process.argv[3]);
const sdk = require(path.join(tsDist, 'index.js'));

(async () => {
  const cfg = new sdk.Configuration({ basePath: baseUrl });
  const petApi = new sdk.PetApi(cfg);
  const storeApi = new sdk.StoreApi(cfg);

  // 1. Create pet #1 via POST /pets
  const created = await petApi.createPet({
    newPet: {
      name: 'Duke',
      photoUrls: ['https://img.example.com/duke.png'],
      status: sdk.PetStatus.Available,
      category: { id: 1, name: 'Mascots' },
    },
  });
  assert.equal(created.id, 1);
  assert.equal(created.name, 'Duke');
  assert.equal(created.status, sdk.PetStatus.Available);

  // 2. List pets via GET /pets
  const listed = await petApi.listPets({
    limit: 10,
    xRequestID: '11111111-2222-3333-4444-555555555555',
  });
  assert.equal(listed.length, 1);
  assert.equal(listed[0].name, 'Duke');

  // 3. Get pet by ID via GET /pets/1
  const fetched = await petApi.getPetById({ petId: 1 });
  assert.equal(fetched.id, 1);
  assert.equal(fetched.category.name, 'Mascots');

  // 4. Patch pet status via PATCH /pets/1 with If-Match header
  const patched = await petApi.updatePetStatus({
    petId: 1,
    ifMatch: 'etag-java-1',
    petStatusUpdate: { status: sdk.PetStatus.Pending, reason: 'reserved-ts' },
  });
  assert.equal(patched.status, sdk.PetStatus.Pending);

  // 5. Store inventory reflects pending=1
  const inv = await storeApi.getInventory();
  assert.equal(inv.pending, 1);

  // 6. Place store order via POST /store/orders
  const order = await storeApi.placeOrder({
    order: { petId: 1, quantity: 3, complete: true },
  });
  assert.equal(order.id, 1);
  assert.equal(order.petId, 1);
  assert.equal(order.quantity, 3);
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("ts_java_srv_driver.cjs");
    let _ = fs::write(&ts_driver_path, ts_driver);

    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&base_url)
        .arg(&ts_dist)
        .output();

    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node ts client: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "ts-fetch client <-> java-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Client 2: Generated async `python-httpx` client hitting the EXACT SAME live JDK 21 java-server (6 requests)
    let py_driver = r#"
import asyncio
import sys

base_url = sys.argv[1]
py_root = sys.argv[2]
sys.path.insert(0, py_root)

from openapi_client import AsyncApiClient, ApiException, Configuration, PetApi
from openapi_client.models.new_pet import NewPet
from openapi_client.models.pet_status import PetStatus

async def main() -> None:
    async with AsyncApiClient(Configuration(host=base_url)) as client:
        pet_api = PetApi(client)

        # 7. Read pet #1 created & patched by TypeScript client
        duke = await pet_api.get_pet_by_id(pet_id=1)
        assert duke.id == 1 and duke.name == "Duke"
        assert duke.status == PetStatus.PENDING

        # 8. Create pet #2 from async python-httpx client
        ferris = await pet_api.create_pet(
            new_pet=NewPet(
                name="Ferris",
                photo_urls=["https://img.example.com/ferris.png"],
                status=PetStatus.AVAILABLE,
            )
        )
        assert ferris.id == 2 and ferris.name == "Ferris"

        # 9. Filter status=available returns only Ferris
        avail = await pet_api.list_pets(
            status=[PetStatus.AVAILABLE],
            x_request_id="22222222-3333-4444-5555-666666666666",
        )
        assert len(avail) == 1 and avail[0].name == "Ferris"

        # 10. PUT /pets/2 replace_pet
        replaced = await pet_api.replace_pet(
            pet_id=2,
            new_pet=NewPet(
                name="Ferris Prime",
                photo_urls=["https://img.example.com/ferris2.png"],
                status=PetStatus.SOLD,
            ),
        )
        assert replaced.name == "Ferris Prime" and replaced.status == PetStatus.SOLD

        # 11. DELETE /pets/2?hard=true
        await pet_api.delete_pet(pet_id=2, hard=True)

        # 12. Verify typed 404 JSON error after delete
        got_404 = False
        try:
            await pet_api.get_pet_by_id(pet_id=2)
        except ApiException as exc:
            assert exc.status == 404, f"expected 404, got {exc.status}"
            got_404 = True
        assert got_404, "expected 404 after deleting pet #2"

asyncio.run(main())
"#;
    let py_driver_path = base_dir.join("py_httpx_java_srv_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);

    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&base_url)
        .arg(&py_httpx_dir)
        .output();

    if let Err(e) = py_out
        .map_err(|e| format!("failed to run python-httpx client against java-server: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "python-httpx async client <-> java-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Client 3: Generated Go client hitting the EXACT SAME live JDK 21 java-server (4 requests)
    let mut verified_total = 12usize;
    if local_go || docker_go_img.is_some() {
        let go_mod = r#"module example.com/javainterop/runner

go 1.21

require example.com/javainterop/petclient v0.0.0

replace example.com/javainterop/petclient => ./petclient
"#;
        let go_test = r#"package runner_test

import (
	"context"
	"os"
	"testing"

	"example.com/javainterop/petclient"
)

func TestGoClientAgainstJavaServer(t *testing.T) {
	baseURL := os.Getenv("JAVA_SRV_BASE_URL")
	if baseURL == "" {
		t.Fatal("JAVA_SRV_BASE_URL not set")
	}
	ctx := context.Background()
	cfg := petclient.NewConfiguration()
	cfg.Servers = []petclient.ServerConfiguration{{URL: baseURL}}
	client := petclient.NewAPIClient(cfg)

	// 13. Read pet #1 created by TS and checked by Python-httpx
	duke, resp, err := client.PetAPI.GetPetById(ctx, 1).Execute()
	if err != nil || resp.StatusCode != 200 || duke.Name != "Duke" {
		t.Fatalf("GetPetById(1) failed: status=%v err=%v pet=%+v", resp, err, duke)
	}

	// 14. Create pet #3 from Go client
	np := petclient.NewNewPet("Gopher")
	np.SetPhotoUrls([]string{"https://img.example.com/gopher.png"})
	np.SetStatus(petclient.PET_STATUS_AVAILABLE)
	gopher, resp, err := client.PetAPI.CreatePet(ctx).NewPet(*np).Execute()
	if err != nil || resp.StatusCode != 201 || gopher.GetId() != 3 || gopher.Name != "Gopher" {
		t.Fatalf("CreatePet failed: status=%v err=%v pet=%+v", resp, err, gopher)
	}

	// 15. Verify Store inventory shows pending=1, available=1
	inv, resp, err := client.StoreAPI.GetInventory(ctx).Execute()
	if err != nil || resp.StatusCode != 200 || inv["pending"] != 1 || inv["available"] != 1 {
		t.Fatalf("GetInventory failed: status=%v err=%v inv=%+v", resp, err, inv)
	}

	// 16. Delete pet #3
	resp, err = client.PetAPI.DeletePet(ctx, 3).Execute()
	if err != nil || resp.StatusCode != 204 {
		t.Fatalf("DeletePet(3) failed: status=%v err=%v", resp, err)
	}
}
"#;
        let _ = fs::write(go_client_dir.join("go.mod"), go_mod);
        let _ = fs::write(go_client_dir.join("interop_test.go"), go_test);

        let go_out = if local_go {
            Command::new("go")
                .args(["test", "-v", "-count=1", "."])
                .current_dir(&go_client_dir)
                .env("JAVA_SRV_BASE_URL", &base_url)
                .output()
        } else {
            let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
            let abs_dir =
                fs::canonicalize(&go_client_dir).unwrap_or_else(|_| go_client_dir.clone());
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "-e",
                    &format!("JAVA_SRV_BASE_URL={base_url}"),
                    "-e",
                    "GOCACHE=/tmp/go-build",
                    "-e",
                    "GOPATH=/tmp/go",
                    "-v",
                    &format!("{}:/work:ro", abs_dir.display()),
                    "-w",
                    "/work",
                    img,
                    "go",
                    "test",
                    "-v",
                    "-count=1",
                    ".",
                ])
                .output()
        };

        if let Err(e) = go_out
            .map_err(|e| format!("failed to run go client against java-server: {e}"))
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "go client <-> java-server failed: {} {}",
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ))
                }
            })
        {
            stop_server(&mut child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 12,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
        verified_total = 16;
    }

    stop_server(&mut child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    RuntimeTestResult {
        suite,
        target: target_label,
        passed: true,
        requests_verified: verified_total,
        elapsed_ms,
        detail: format!(
            "{verified_total} live cross-language requests verified: generated JDK 21 java-server (HttpServer + virtual threads) <-> generated typescript-fetch + async python-httpx + go clients (shared state, POST/GET/PATCH/PUT/DELETE/404)"
        ),
    }
}

/// Suite 10: Compiles & boots a LIVE generated `typescript-node-server` (zero-dependency Node
/// `node:http`) server implementing `PetApiHandler` + `StoreApiHandler` on ephemeral
/// `127.0.0.1:0`, then drives it LIVE over real HTTP from generated `python-httpx` (async),
/// `go`, and `rust` clients sharing live in-memory server state!
fn run_ts_node_server_client_server_interop_live(
    tmp_root: &Path,
    tsc: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-ts-node-server<->clients".to_string();
    let target_label = "typescript-node-server<->py-httpx+go+rs".to_string();

    let base_dir = tmp_root.join("interop-ts-node-server-multi");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let ts_srv_src = base_dir.join("ts-server-src");
    let ts_srv_dist = base_dir.join("ts-server-dist");
    let py_httpx_dir = base_dir.join("py-httpx-client");
    let go_client_dir = base_dir.join("go-client");
    let rs_base_dir = base_dir.join("rs-workspace");
    let rs_pet_dir = rs_base_dir.join("rs-pet");
    let rs_runner_dir = rs_base_dir.join("rs-runner");

    let default_opts = GeneratorOptions::default();
    let mut go_props = BTreeMap::new();
    go_props.insert(
        "moduleName".to_string(),
        "example.com/tsnodeinterop/petclient".to_string(),
    );
    let go_opts = GeneratorOptions {
        package_name: Some("petclient".to_string()),
        additional_properties: go_props,
        ..GeneratorOptions::default()
    };
    let rs_opts = GeneratorOptions {
        package_name: Some("pet_ts_srv_rs".to_string()),
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::TypescriptNodeServer,
        &default_opts,
        &ts_srv_src,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::PythonHttpx,
            &default_opts,
            &py_httpx_dir,
        )
    })
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Go,
            &go_opts,
            &go_client_dir.join("petclient"),
        )
    })
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Rust,
            &rs_opts,
            &rs_pet_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let ambient_dts = r#"declare module 'node:http' {
    export interface IncomingHttpHeaders {
        [header: string]: string | string[] | undefined;
    }
    export interface IncomingMessage {
        method?: string;
        url?: string;
        headers: IncomingHttpHeaders;
        on(event: 'data', listener: (chunk: Uint8Array | string) => void): this;
        on(event: 'end', listener: () => void): this;
        on(event: 'error', listener: (err: Error) => void): this;
        on(event: string, listener: (...args: any[]) => void): this;
    }
    export interface ServerResponse {
        writeHead(statusCode: number, headers?: Record<string, string | string[] | number>): this;
        end(chunk?: Uint8Array | string, cb?: () => void): this;
    }
    export interface AddressInfo {
        address: string;
        family: string;
        port: number;
    }
    export interface Server {
        listen(port?: number, hostname?: string, listeningListener?: () => void): this;
        address(): AddressInfo | string | null;
        close(callback?: (err?: Error) => void): this;
    }
    export function createServer(
        requestListener?: (req: IncomingMessage, res: ServerResponse) => void,
    ): Server;
}
"#;

    let ts_main = r#"import {
    createServer,
    created,
    noContent,
    ok,
    HttpError,
    PetStatus,
    type CreatePetRequest,
    type DeletePetRequest,
    type GetPetByIdRequest,
    type ListPetsRequest,
    type Order,
    type Pet,
    type PetApiHandler,
    type PlaceOrderRequest,
    type ReplacePetRequest,
    type StoreApiHandler,
    type UpdatePetStatusRequest,
} from './index';

class InMemoryPetstore implements PetApiHandler, StoreApiHandler {
    private nextPetId = 0;
    private nextOrderId = 0;
    private readonly pets = new Map<number, Pet>();
    private readonly orders = new Map<number, Order>();

    listPets(request: ListPetsRequest) {
        const ids = Array.from(this.pets.keys()).sort((a, b) => a - b);
        let out: Pet[] = [];
        for (const id of ids) {
            const p = this.pets.get(id);
            if (!p) continue;
            if (request.status && request.status.length > 0) {
                if (!p.status || !request.status.includes(p.status)) {
                    continue;
                }
            }
            out.push(p);
        }
        if (request.limit !== undefined && request.limit < out.length) {
            out = out.slice(0, Math.max(0, request.limit));
        }
        return ok(out);
    }

    createPet(request: CreatePetRequest) {
        const id = ++this.nextPetId;
        const np = request.newPet;
        const pet: Pet = {
            id,
            name: np.name,
            category: np.category,
            photoUrls: np.photoUrls ?? [],
            tags: np.tags,
            status: np.status ?? PetStatus.Available,
        };
        this.pets.set(id, pet);
        return created(pet);
    }

    getPetById(request: GetPetByIdRequest) {
        const pet = this.pets.get(request.petId);
        if (!pet) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        return ok(pet);
    }

    replacePet(request: ReplacePetRequest) {
        if (!this.pets.has(request.petId)) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        const np = request.newPet;
        const pet: Pet = {
            id: request.petId,
            name: np.name,
            category: np.category,
            photoUrls: np.photoUrls ?? [],
            tags: np.tags,
            status: np.status ?? PetStatus.Available,
        };
        this.pets.set(request.petId, pet);
        return ok(pet);
    }

    updatePetStatus(request: UpdatePetStatusRequest) {
        const existing = this.pets.get(request.petId);
        if (!existing) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        const updated: Pet = {
            ...existing,
            status: request.petStatusUpdate.status,
        };
        this.pets.set(request.petId, updated);
        return ok(updated);
    }

    deletePet(request: DeletePetRequest) {
        if (!this.pets.delete(request.petId)) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        return noContent();
    }

    getInventory() {
        const counts: { [key: string]: number } = {};
        for (const p of this.pets.values()) {
            if (p.status) {
                counts[p.status] = (counts[p.status] || 0) + 1;
            }
        }
        return ok(counts);
    }

    placeOrder(request: PlaceOrderRequest) {
        const o = request.order;
        const id = o.id && o.id !== 0 ? o.id : ++this.nextOrderId;
        const saved: Order = {
            ...o,
            id,
            complete: o.complete ?? true,
        };
        this.orders.set(id, saved);
        return ok(saved);
    }
}

const impl = new InMemoryPetstore();
const server = createServer({ petApi: impl, storeApi: impl }, { basePath: '' });
server.listen(0, '127.0.0.1', () => {
    const addr = server.address();
    if (addr && typeof addr === 'object') {
        console.log(`PORT=${addr.port}`);
    }
});
"#;

    if let Err(e) = fs::write(ts_srv_src.join("__ambient_node_http.d.ts"), ambient_dts)
        .and_then(|_| fs::write(ts_srv_src.join("main.ts"), ts_main))
        .map_err(|e| e.to_string())
        .and_then(|_| compile_ts_to_cjs(&ts_srv_src, &ts_srv_dist, tsc))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("typescript-node-server compile failed: {e}"),
        };
    }

    let mut child = match Command::new("node")
        .arg(ts_srv_dist.join("main.js"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn node server: {e}"),
            };
        }
    };

    let stop_server = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };

    let mut bound_port: Option<u16> = None;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() {
            if let Some(p_str) = line.trim().strip_prefix("PORT=") {
                bound_port = p_str.parse::<u16>().ok();
            }
        }
    }

    let Some(port) = bound_port else {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "typescript-node-server did not emit PORT=<n> on startup".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    // Client 1: Generated async `python-httpx` client hitting live Node TS server (6 requests)
    let py_driver = r#"
import asyncio
import sys

base_url = sys.argv[1]
py_root = sys.argv[2]
sys.path.insert(0, py_root)

from openapi_client import AsyncApiClient, Configuration, PetApi, StoreApi
from openapi_client.models.category import Category
from openapi_client.models.new_pet import NewPet
from openapi_client.models.order import Order
from openapi_client.models.pet_status import PetStatus
from openapi_client.models.pet_status_update import PetStatusUpdate

async def main() -> None:
    async with AsyncApiClient(Configuration(host=base_url)) as client:
        pet_api = PetApi(client)
        store_api = StoreApi(client)

        # 1. POST /pets
        created = await pet_api.create_pet(
            new_pet=NewPet(
                name="NodeRex",
                photo_urls=["https://img.example.com/noderex.png"],
                status=PetStatus.AVAILABLE,
                category=Category(id=7, name="Canines"),
            )
        )
        assert created.id == 1 and created.name == "NodeRex"
        assert created.status == PetStatus.AVAILABLE

        # 2. GET /pets?limit=10 with X-Request-ID header
        listed = await pet_api.list_pets(
            limit=10,
            x_request_id="aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        )
        assert len(listed) == 1 and listed[0].name == "NodeRex"

        # 3. GET /pets/1
        fetched = await pet_api.get_pet_by_id(pet_id=1)
        assert fetched.id == 1 and fetched.category is not None and fetched.category.name == "Canines"

        # 4. PATCH /pets/1 with If-Match header
        patched = await pet_api.update_pet_status(
            pet_id=1,
            if_match="etag-node-1",
            pet_status_update=PetStatusUpdate(status=PetStatus.PENDING, reason="vet-visit"),
        )
        assert patched.status == PetStatus.PENDING

        # 5. POST /store/orders
        order = await store_api.place_order(
            order=Order(pet_id=1, quantity=2, complete=True)
        )
        assert order.id == 1 and order.pet_id == 1 and order.quantity == 2

        # 6. GET /store/inventory
        inv = await store_api.get_inventory()
        assert inv.get("pending") == 1

asyncio.run(main())
"#;
    let py_driver_path = base_dir.join("py_ts_srv_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);

    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&base_url)
        .arg(&py_httpx_dir)
        .output();

    if let Err(e) = py_out
        .map_err(|e| format!("failed to run python-httpx against ts-node-server: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "python-httpx <-> typescript-node-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    let mut verified_total = 6usize;

    // Client 2: Generated Go client hitting the EXACT SAME live Node TS server (5 requests)
    if local_go || docker_go_img.is_some() {
        let go_mod = r#"module example.com/tsnodeinterop/runner

go 1.21

require example.com/tsnodeinterop/petclient v0.0.0

replace example.com/tsnodeinterop/petclient => ./petclient
"#;
        let go_test = r#"package runner_test

import (
	"context"
	"os"
	"testing"

	"example.com/tsnodeinterop/petclient"
)

func TestGoClientAgainstTsNodeServer(t *testing.T) {
	baseURL := os.Getenv("TS_NODE_SRV_URL")
	if baseURL == "" {
		t.Fatal("TS_NODE_SRV_URL not set")
	}
	ctx := context.Background()
	cfg := petclient.NewConfiguration()
	cfg.Servers = []petclient.ServerConfiguration{{URL: baseURL}}
	client := petclient.NewAPIClient(cfg)

	// 7. Read pet #1 created & patched by Python-httpx
	rex, resp, err := client.PetAPI.GetPetById(ctx, 1).Execute()
	if err != nil || resp.StatusCode != 200 || rex.Name != "NodeRex" || rex.GetStatus() != petclient.PET_STATUS_PENDING {
		t.Fatalf("GetPetById(1) failed: status=%v err=%v pet=%+v", resp, err, rex)
	}

	// 8. Create pet #2 from Go client
	np := petclient.NewNewPet("Gopher")
	np.SetPhotoUrls([]string{"https://img.example.com/gopher.png"})
	np.SetStatus(petclient.PET_STATUS_AVAILABLE)
	gopher, resp, err := client.PetAPI.CreatePet(ctx).NewPet(*np).Execute()
	if err != nil || resp.StatusCode != 201 || gopher.GetId() != 2 || gopher.Name != "Gopher" {
		t.Fatalf("CreatePet failed: status=%v err=%v pet=%+v", resp, err, gopher)
	}

	// 9. Filter status=available returns only Gopher
	avail, resp, err := client.PetAPI.ListPets(ctx).Status([]petclient.PetStatus{petclient.PET_STATUS_AVAILABLE}).Execute()
	if err != nil || resp.StatusCode != 200 || len(avail) != 1 || avail[0].Name != "Gopher" {
		t.Fatalf("ListPets(available) failed: status=%v err=%v pets=%+v", resp, err, avail)
	}

	// 10. PUT /pets/2 replace with Gopher Prime (sold)
	rep := petclient.NewNewPet("Gopher Prime")
	rep.SetPhotoUrls([]string{"https://img.example.com/gopher2.png"})
	rep.SetStatus(petclient.PET_STATUS_SOLD)
	replaced, resp, err := client.PetAPI.ReplacePet(ctx, 2).NewPet(*rep).Execute()
	if err != nil || resp.StatusCode != 200 || replaced.Name != "Gopher Prime" || replaced.GetStatus() != petclient.PET_STATUS_SOLD {
		t.Fatalf("ReplacePet(2) failed: status=%v err=%v pet=%+v", resp, err, replaced)
	}

	// 11. GET /store/inventory shows pending=1, sold=1
	inv, resp, err := client.StoreAPI.GetInventory(ctx).Execute()
	if err != nil || resp.StatusCode != 200 || inv["pending"] != 1 || inv["sold"] != 1 {
		t.Fatalf("GetInventory failed: status=%v err=%v inv=%+v", resp, err, inv)
	}
}
"#;
        let _ = fs::write(go_client_dir.join("go.mod"), go_mod);
        let _ = fs::write(go_client_dir.join("interop_test.go"), go_test);

        let go_out = if local_go {
            Command::new("go")
                .args(["test", "-v", "-count=1", "."])
                .current_dir(&go_client_dir)
                .env("TS_NODE_SRV_URL", &base_url)
                .output()
        } else {
            let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
            let abs_dir =
                fs::canonicalize(&go_client_dir).unwrap_or_else(|_| go_client_dir.clone());
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "-e",
                    &format!("TS_NODE_SRV_URL={base_url}"),
                    "-e",
                    "GOCACHE=/tmp/go-build",
                    "-e",
                    "GOPATH=/tmp/go",
                    "-v",
                    &format!("{}:/work:ro", abs_dir.display()),
                    "-w",
                    "/work",
                    img,
                    "go",
                    "test",
                    "-v",
                    "-count=1",
                    ".",
                ])
                .output()
        };

        if let Err(e) = go_out
            .map_err(|e| format!("failed to run go client against ts-node-server: {e}"))
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "go client <-> typescript-node-server failed: {} {}",
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ))
                }
            })
        {
            stop_server(&mut child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: verified_total,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
        verified_total += 5;
    }

    // Client 3: Generated Rust client hitting the EXACT SAME live Node TS server (5 requests)
    let _ = fs::create_dir_all(rs_runner_dir.join("src"));
    let _ = fs::create_dir_all(rs_runner_dir.join("tests"));
    let _ = fs::write(rs_runner_dir.join("src/lib.rs"), "");
    let runner_toml = r#"[package]
name = "rs_ts_node_runner"
version = "0.1.0"
edition = "2021"

[dependencies]
pet_ts_srv_rs = { path = "../rs-pet" }
"#;
    let _ = fs::write(rs_runner_dir.join("Cargo.toml"), runner_toml);
    let ws_toml = "[workspace]\nresolver = \"2\"\nmembers = [\"rs-pet\", \"rs-runner\"]\n";
    let _ = fs::write(rs_base_dir.join("Cargo.toml"), ws_toml);
    let _ = fs::copy("Cargo.lock", rs_base_dir.join("Cargo.lock"));

    let rs_test = r#"
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;

struct TcpTransport;

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn send_http(
    method: &str,
    url: &str,
    query: &[(String, String)],
    headers: &BTreeMap<String, String>,
    body: Option<&[u8]>,
) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), String> {
    let without_scheme = url
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported URL scheme: {url}"))?;
    let (host_port, raw_path) = match without_scheme.find('/') {
        Some(idx) => (&without_scheme[..idx], &without_scheme[idx..]),
        None => (without_scheme, "/"),
    };
    let mut target = raw_path.to_string();
    if !query.is_empty() {
        target.push('?');
        for (i, (k, v)) in query.iter().enumerate() {
            if i > 0 {
                target.push('&');
            }
            target.push_str(&pct_encode(k));
            target.push('=');
            target.push_str(&pct_encode(v));
        }
    }
    let mut stream = TcpStream::connect(host_port).map_err(|e| format!("connect {host_port}: {e}"))?;
    let mut req_buf = Vec::new();
    req_buf.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    req_buf.extend_from_slice(format!("Host: {host_port}\r\n").as_bytes());
    req_buf.extend_from_slice(b"Connection: close\r\n");
    for (k, v) in headers {
        req_buf.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    if let Some(bytes) = body {
        req_buf.extend_from_slice(format!("Content-Length: {}\r\n", bytes.len()).as_bytes());
    }
    req_buf.extend_from_slice(b"\r\n");
    if let Some(bytes) = body {
        req_buf.extend_from_slice(bytes);
    }
    stream.write_all(&req_buf).map_err(|e| format!("write: {e}"))?;
    stream.flush().map_err(|e| format!("flush: {e}"))?;
    let mut raw_resp = Vec::new();
    stream.read_to_end(&mut raw_resp).map_err(|e| format!("read: {e}"))?;
    let split = raw_resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let head = String::from_utf8_lossy(&raw_resp[..split]);
    let resp_body = raw_resp[split + 4..].to_vec();
    let mut lines = head.lines();
    let status_line = lines.next().ok_or_else(|| "missing status line".to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("bad status line: {status_line}"))?
        .parse()
        .map_err(|e| format!("bad status code: {e}"))?;
    let mut resp_headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            resp_headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, resp_headers, resp_body))
}

impl pet_ts_srv_rs::apis::HttpTransport for TcpTransport {
    fn send(
        &self,
        request: pet_ts_srv_rs::apis::HttpRequest,
    ) -> Result<pet_ts_srv_rs::apis::HttpResponse, String> {
        let (status, headers, body) = send_http(
            &request.method,
            &request.url,
            &request.query,
            &request.headers,
            request.body.as_deref(),
        )?;
        Ok(pet_ts_srv_rs::apis::HttpResponse { status, headers, body })
    }
}

#[test]
fn rust_client_against_live_ts_node_server() {
    let base_url = std::env::var("TS_NODE_SRV_URL").expect("TS_NODE_SRV_URL");
    let transport = TcpTransport;
    let cfg = pet_ts_srv_rs::apis::Configuration::new(&base_url);
    let pet_api = pet_ts_srv_rs::apis::PetApi::new(&cfg, &transport);

    // 12. Read pet #1 created by Python-httpx
    let rex = pet_api.get_pet_by_id(1).expect("get_pet_by_id(1)");
    assert_eq!(rex.id, 1);
    assert_eq!(rex.name, "NodeRex");
    assert_eq!(rex.status, Some(pet_ts_srv_rs::models::PetStatus::Pending));

    // 13. Create pet #3 (Ferris)
    let created = pet_api
        .create_pet(pet_ts_srv_rs::models::NewPet {
            name: "Ferris".to_string(),
            category: None,
            photo_urls: Some(vec!["https://img.example.com/ferris.png".to_string()]),
            tags: None,
            status: Some(pet_ts_srv_rs::models::PetStatus::Available),
        })
        .expect("create_pet(Ferris)");
    assert_eq!(created.id, 3);
    assert_eq!(created.name, "Ferris");

    // 14. List pets with status=available -> returns Ferris
    let avail = pet_api
        .list_pets(None, Some(vec![pet_ts_srv_rs::models::PetStatus::Available]), None)
        .expect("list_pets(available)");
    assert_eq!(avail.len(), 1);
    assert_eq!(avail[0].name, "Ferris");

    // 15. DELETE /pets/3?hard=true -> 204
    pet_api.delete_pet(3, Some(true)).expect("delete_pet(3)");

    // 16. GET /pets/3 -> 404 error
    let err = pet_api.get_pet_by_id(3).expect_err("expected 404 after delete");
    match err {
        pet_ts_srv_rs::apis::ApiError::ResponseError(resp) => assert_eq!(resp.status, 404),
        other => panic!("expected ResponseError(404), got {other:?}"),
    }
}
"#;
    let _ = fs::write(rs_runner_dir.join("tests/ts_node_interop.rs"), rs_test);

    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let rs_out = Command::new("cargo")
        .args(["test", "-p", "rs_ts_node_runner", "--offline"])
        .current_dir(&rs_base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .env("TS_NODE_SRV_URL", &base_url)
        .output();

    stop_server(&mut child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    match rs_out {
        Ok(o) if o.status.success() => {
            verified_total += 5;
            RuntimeTestResult {
                suite,
                target: target_label,
                passed: true,
                requests_verified: verified_total,
                elapsed_ms,
                detail: format!(
                    "{verified_total} live cross-language requests verified: generated zero-dependency typescript-node-server (node:http) <-> generated async python-httpx + go + rust clients (shared state, POST/GET/PATCH/PUT/DELETE/404)"
                ),
            }
        }
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: verified_total,
            elapsed_ms,
            detail: format!(
                "rust client <-> typescript-node-server failed: {}",
                String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .take(12)
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: verified_total,
            elapsed_ms,
            detail: format!("failed to run cargo test for rust client: {e}"),
        },
    }
}

/// Suite 11: Boots a LIVE generated `php-server` (PHP 8.3 built-in HTTP server `php -S` via
/// local `php` or Docker `php:8.3-cli-alpine` fallback) implementing `PetApiHandlerInterface` +
/// `StoreApiHandlerInterface`, then drives it LIVE over real HTTP from generated
/// `typescript-fetch` (Node) and `python-httpx` (async Python 3) clients sharing live state!
fn run_php_server_client_server_interop_live(
    tmp_root: &Path,
    tsc: &Path,
    local_php: bool,
    docker_php_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-php-server<->clients".to_string();
    let target_label = "php-server<->ts+py-httpx".to_string();

    if !local_php && docker_php_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `php` nor Docker PHP 8.3 image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-php-server-multi");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let php_srv_dir = base_dir.join("php-server");
    let ts_src = base_dir.join("ts-src");
    let ts_dist = base_dir.join("ts-dist");
    let py_httpx_dir = base_dir.join("py-httpx-client");
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::PhpServer,
        &default_opts,
        &php_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &default_opts,
            &ts_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&ts_src, &ts_dist, tsc))
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::PythonHttpx,
            &default_opts,
            &py_httpx_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    let php_entry = r#"<?php
declare(strict_types=1);

require_once __DIR__ . '/lib/autoload.php';

use OpenAPI\Server\Api\PetApiController;
use OpenAPI\Server\Api\PetApiHandlerInterface;
use OpenAPI\Server\Api\StoreApiController;
use OpenAPI\Server\Api\StoreApiHandlerInterface;
use OpenAPI\Server\ApiServerException;
use OpenAPI\Server\Model\NewPet;
use OpenAPI\Server\Model\Order;
use OpenAPI\Server\Model\Pet;
use OpenAPI\Server\Model\PetStatus;
use OpenAPI\Server\Model\PetStatusUpdate;
use OpenAPI\Server\Router;
use OpenAPI\Server\ServerRequest;
use OpenAPI\Server\ServerResponse;

final class FileBackedPetstore implements PetApiHandlerInterface, StoreApiHandlerInterface
{
    public function __construct(private readonly string $stateFile) {}

    /** @return array{nextPetId: int, nextOrderId: int, pets: array<string, array<string, mixed>>, orders: array<string, array<string, mixed>>} */
    private function loadState(): array
    {
        if (!is_file($this->stateFile)) {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        $raw = file_get_contents($this->stateFile);
        if (!is_string($raw) || $raw === '') {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        $decoded = json_decode($raw, true);
        if (!is_array($decoded)) {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        return [
            'nextPetId' => (int) ($decoded['nextPetId'] ?? 0),
            'nextOrderId' => (int) ($decoded['nextOrderId'] ?? 0),
            'pets' => is_array($decoded['pets'] ?? null) ? $decoded['pets'] : [],
            'orders' => is_array($decoded['orders'] ?? null) ? $decoded['orders'] : [],
        ];
    }

    /** @param array{nextPetId: int, nextOrderId: int, pets: array<string, array<string, mixed>>, orders: array<string, array<string, mixed>>} $state */
    private function saveState(array $state): void
    {
        file_put_contents($this->stateFile, json_encode($state), LOCK_EX);
    }

    public function listPets(?int $limit, ?array $status, ?string $x_request_id, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        ksort($state['pets'], SORT_NUMERIC);
        $allowed = null;
        if ($status !== null && $status !== []) {
            $allowed = array_map(
                static fn (mixed $s): string => $s instanceof PetStatus ? $s->value : (string) $s,
                $status,
            );
        }
        $out = [];
        foreach ($state['pets'] as $row) {
            $pet = Pet::fromArray($row);
            if ($allowed !== null) {
                $st = $pet->status?->value;
                if ($st === null || !in_array($st, $allowed, true)) {
                    continue;
                }
            }
            $out[] = $pet;
        }
        if ($limit !== null && $limit < count($out)) {
            $out = array_slice($out, 0, max(0, $limit));
        }
        return ServerResponse::ok($out);
    }

    public function createPet(NewPet $new_pet, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $id = ++$state['nextPetId'];
        $pet = new Pet(
            id: $id,
            name: $new_pet->name,
            photo_urls: $new_pet->photo_urls ?? [],
            category: $new_pet->category,
            tags: $new_pet->tags,
            status: $new_pet->status ?? PetStatus::AVAILABLE,
        );
        $state['pets'][(string) $id] = $pet->toArray();
        $this->saveState($state);
        return ServerResponse::created($pet);
    }

    public function getPetById(int $pet_id, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        return ServerResponse::ok(Pet::fromArray($state['pets'][$key]));
    }

    public function replacePet(int $pet_id, NewPet $new_pet, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        $pet = new Pet(
            id: $pet_id,
            name: $new_pet->name,
            photo_urls: $new_pet->photo_urls ?? [],
            category: $new_pet->category,
            tags: $new_pet->tags,
            status: $new_pet->status ?? PetStatus::AVAILABLE,
        );
        $state['pets'][$key] = $pet->toArray();
        $this->saveState($state);
        return ServerResponse::ok($pet);
    }

    public function updatePetStatus(int $pet_id, string $if_match, PetStatusUpdate $pet_status_update, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        $existing = Pet::fromArray($state['pets'][$key]);
        $updated = new Pet(
            id: $existing->id,
            name: $existing->name,
            photo_urls: $existing->photo_urls,
            category: $existing->category,
            tags: $existing->tags,
            status: $pet_status_update->status,
            birth_date: $existing->birth_date,
            weight_kg: $existing->weight_kg,
        );
        $state['pets'][$key] = $updated->toArray();
        $this->saveState($state);
        return ServerResponse::ok($updated);
    }

    public function deletePet(int $pet_id, ?bool $hard, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        unset($state['pets'][$key]);
        $this->saveState($state);
        return ServerResponse::noContent();
    }

    public function getInventory(ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $counts = [];
        foreach ($state['pets'] as $row) {
            $pet = Pet::fromArray($row);
            if ($pet->status !== null) {
                $k = $pet->status->value;
                $counts[$k] = ($counts[$k] ?? 0) + 1;
            }
        }
        return ServerResponse::ok($counts);
    }

    public function placeOrder(Order $order, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $id = ($order->id !== null && $order->id !== 0) ? $order->id : ++$state['nextOrderId'];
        $saved = new Order(
            pet_id: $order->pet_id,
            quantity: $order->quantity,
            id: $id,
            ship_date: $order->ship_date,
            status: $order->status,
            complete: $order->complete ?? true,
        );
        $state['orders'][(string) $id] = $saved->toArray();
        $this->saveState($state);
        return ServerResponse::ok($saved);
    }
}

$stateFile = getenv('PETSTORE_STATE_FILE');
if (!is_string($stateFile) || $stateFile === '') {
    $stateFile = sys_get_temp_dir() . '/oapi_php_server_state.json';
}

$impl = new FileBackedPetstore($stateFile);
$router = new Router(basePath: '');
(new PetApiController($impl))->register($router);
(new StoreApiController($impl))->register($router);
$router->handleGlobals();
"#;

    let entry_path = php_srv_dir.join("server_entry.php");
    if let Err(e) = fs::write(&entry_path, php_entry) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write PHP server entry script: {e}"),
        };
    }

    // Reserve an ephemeral loopback port for `php -S 127.0.0.1:<port>`
    let port = match TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()) {
        Ok(addr) => addr.port(),
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to pick ephemeral port: {e}"),
            };
        }
    };

    let state_file = format!(
        "/tmp/oapi_php_srv_state_{}_{}.json",
        std::process::id(),
        port
    );
    let _ = fs::remove_file(&state_file);
    let docker_container_name = format!("oapi-php-srv-interop-{}-{}", std::process::id(), port);
    let bind_addr = format!("127.0.0.1:{port}");

    let mut child = if local_php {
        match Command::new("php")
            .args(["-S", &bind_addr])
            .arg(&entry_path)
            .env("PETSTORE_STATE_FILE", &state_file)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn local php -S server: {e}"),
                };
            }
        }
    } else {
        let img = docker_php_img.unwrap_or("php:8.3-cli-alpine");
        let abs_dir = fs::canonicalize(&php_srv_dir).unwrap_or_else(|_| php_srv_dir.clone());
        match Command::new("docker")
            .args([
                "run",
                "--rm",
                "--name",
                &docker_container_name,
                "--network",
                "host",
                "-e",
                &format!("PETSTORE_STATE_FILE={state_file}"),
                "-v",
                &format!("{}:/work:ro", abs_dir.display()),
                img,
                "php",
                "-S",
                &bind_addr,
                "/work/server_entry.php",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn docker php -S server: {e}"),
                };
            }
        }
    };

    let stop_server = |child: &mut std::process::Child| {
        if !local_php {
            let _ = Command::new("docker")
                .args(["rm", "-f", &docker_container_name])
                .output();
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(&state_file);
    };

    // Wait until PHP built-in HTTP server is accepting TCP connections on 127.0.0.1:<port>
    let mut ready = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            let mut err_buf = String::new();
            if let Some(mut se) = child.stderr.take() {
                let _ = se.read_to_string(&mut err_buf);
            }
            stop_server(&mut child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("php -S exited early ({status}): {}", err_buf.trim()),
            };
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }

    if !ready {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("php -S did not listen on 127.0.0.1:{port} within 10s"),
        };
    }

    let base_url = format!("http://127.0.0.1:{port}");

    // Client 1: Generated TypeScript-fetch client hitting LIVE PHP 8.3 server (6 requests)
    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const baseUrl = process.argv[2];
const tsDist = path.resolve(process.argv[3]);
const sdk = require(path.join(tsDist, 'index.js'));

(async () => {
  const cfg = new sdk.Configuration({ basePath: baseUrl });
  const petApi = new sdk.PetApi(cfg);
  const storeApi = new sdk.StoreApi(cfg);

  // 1. POST /pets
  const created = await petApi.createPet({
    newPet: {
      name: 'ElePHPant',
      photoUrls: ['https://img.example.com/elephpant.png'],
      status: sdk.PetStatus.Available,
      category: { id: 8, name: 'Pachyderms' },
    },
  });
  assert.equal(created.id, 1);
  assert.equal(created.name, 'ElePHPant');
  assert.equal(created.status, sdk.PetStatus.Available);

  // 2. GET /pets?limit=10 + X-Request-ID header
  const listed = await petApi.listPets({
    limit: 10,
    xRequestID: '12345678-1234-1234-1234-1234567890ab',
  });
  assert.equal(listed.length, 1);
  assert.equal(listed[0].name, 'ElePHPant');

  // 3. GET /pets/1
  const fetched = await petApi.getPetById({ petId: 1 });
  assert.equal(fetched.id, 1);
  assert.equal(fetched.category.name, 'Pachyderms');

  // 4. PATCH /pets/1 with If-Match header
  const patched = await petApi.updatePetStatus({
    petId: 1,
    ifMatch: 'etag-php-1',
    petStatusUpdate: { status: sdk.PetStatus.Pending, reason: 'php-check' },
  });
  assert.equal(patched.status, sdk.PetStatus.Pending);

  // 5. POST /store/orders
  const order = await storeApi.placeOrder({
    order: { petId: 1, quantity: 4, complete: true },
  });
  assert.equal(order.id, 1);
  assert.equal(order.petId, 1);
  assert.equal(order.quantity, 4);

  // 6. GET /store/inventory
  const inv = await storeApi.getInventory();
  assert.equal(inv.pending, 1);
})().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("ts_php_srv_driver.cjs");
    let _ = fs::write(&ts_driver_path, ts_driver);

    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&base_url)
        .arg(&ts_dist)
        .output();

    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node ts client against php-server: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "ts-fetch <-> php-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_server(&mut child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    // Client 2: Generated async `python-httpx` client hitting the EXACT SAME live PHP 8.3 server (6 requests)
    let py_driver = r#"
import asyncio
import sys

base_url = sys.argv[1]
py_root = sys.argv[2]
sys.path.insert(0, py_root)

from openapi_client import AsyncApiClient, ApiException, Configuration, PetApi
from openapi_client.models.new_pet import NewPet
from openapi_client.models.pet_status import PetStatus

async def main() -> None:
    async with AsyncApiClient(Configuration(host=base_url)) as client:
        pet_api = PetApi(client)

        # 7. Read pet #1 created & patched by TypeScript client
        ele = await pet_api.get_pet_by_id(pet_id=1)
        assert ele.id == 1 and ele.name == "ElePHPant"
        assert ele.status == PetStatus.PENDING

        # 8. Create pet #2 from async python-httpx client
        duck = await pet_api.create_pet(
            new_pet=NewPet(
                name="PyDuck",
                photo_urls=["https://img.example.com/pyduck.png"],
                status=PetStatus.AVAILABLE,
            )
        )
        assert duck.id == 2 and duck.name == "PyDuck"

        # 9. Repeated query params ?status=available&status=pending return BOTH pets
        both = await pet_api.list_pets(
            status=[PetStatus.AVAILABLE, PetStatus.PENDING],
            x_request_id="99999999-8888-7777-6666-555555555555",
        )
        assert len(both) == 2

        # 10. PUT /pets/2 replace_pet
        replaced = await pet_api.replace_pet(
            pet_id=2,
            new_pet=NewPet(
                name="PyDuck Prime",
                photo_urls=["https://img.example.com/pyduck2.png"],
                status=PetStatus.SOLD,
            ),
        )
        assert replaced.name == "PyDuck Prime" and replaced.status == PetStatus.SOLD

        # 11. DELETE /pets/2?hard=true -> 204
        await pet_api.delete_pet(pet_id=2, hard=True)

        # 12. GET /pets/2 -> 404 JSON error
        got_404 = False
        try:
            await pet_api.get_pet_by_id(pet_id=2)
        except ApiException as exc:
            assert exc.status == 404, f"expected 404, got {exc.status}"
            got_404 = True
        assert got_404, "expected 404 after deleting pet #2"

asyncio.run(main())
"#;
    let py_driver_path = base_dir.join("py_httpx_php_srv_driver.py");
    let _ = fs::write(&py_driver_path, py_driver);

    let py_out = Command::new("python3")
        .arg(&py_driver_path)
        .arg(&base_url)
        .arg(&py_httpx_dir)
        .output();

    stop_server(&mut child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match py_out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 12,
            elapsed_ms,
            detail: "12 live cross-language requests verified: generated PHP 8.3 php-server (`php -S`) <-> generated typescript-fetch + async python-httpx clients (shared state, repeated query params, POST/GET/PATCH/PUT/DELETE/404)".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!(
                "python-httpx <-> php-server failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 6,
            elapsed_ms,
            detail: format!("failed to run python-httpx client against php-server: {e}"),
        },
    }
}

/// 12th live runtime suite: invokes `initialize`, `ping`, `tools/list`, and `tools/call` (plus
/// newline-delimited JSON-RPC 2.0 stdio framing & error handling) on a compiled generated
/// `typescript-mcp-server` talking LIVE over HTTP to a compiled generated `rust-axum` server!
fn run_ts_mcp_server_rust_axum_live(tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-mcp-server<->rust-axum".to_string();
    let target_label = "typescript-mcp-server<->rust-axum".to_string();
    let base_dir = tmp_root.join("interop-mcp-axum");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let axum_dir = base_dir.join("axum_petstore");
    let mcp_src = base_dir.join("mcp-src");
    let mcp_dist = base_dir.join("mcp-dist");

    let axum_opts = GeneratorOptions {
        package_name: Some("rt_mcp_axum_petstore".to_string()),
        ..GeneratorOptions::default()
    };
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::RustAxum,
        &axum_opts,
        &axum_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptMcpServer,
            &default_opts,
            &mcp_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&mcp_src, &mcp_dist, tsc))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    let ws_toml = r#"[workspace]
resolver = "2"
members = [
    "axum_petstore",
    "server_bin",
]
"#;
    let srv_toml = r#"[package]
name = "rt_mcp_axum_server_bin"
version = "0.1.0"
edition = "2021"

[dependencies]
rt_mcp_axum_petstore = { path = "../axum_petstore" }
"#;
    let srv_main = r#"#![forbid(unsafe_code)]

use rt_mcp_axum_petstore::apis::pet_api::{
    CreatePetResponse, DeletePetPathParams, DeletePetQueryParams, DeletePetResponse,
    GetPetByIdPathParams, GetPetByIdResponse, ListPetsHeaderParams, ListPetsQueryParams,
    ListPetsResponse, PetApi, ReplacePetPathParams, ReplacePetResponse,
    UpdatePetStatusHeaderParams, UpdatePetStatusPathParams, UpdatePetStatusResponse,
};
use rt_mcp_axum_petstore::apis::store_api::{
    GetInventoryResponse, PlaceOrderResponse, StoreApi,
};
use rt_mcp_axum_petstore::models::{NewPet, Order, Pet, PetStatus, PetStatusUpdate};
use rt_mcp_axum_petstore::server::{Json, Path, Query, ServerError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct StoreState {
    next_pet_id: i64,
    next_order_id: i64,
    pets: BTreeMap<i64, Pet>,
    orders: BTreeMap<i64, Order>,
}

#[derive(Default)]
struct PetstoreServer {
    state: Mutex<StoreState>,
}

impl PetApi for PetstoreServer {
    fn list_pets(
        &self,
        query: Query<ListPetsQueryParams>,
        _headers: ListPetsHeaderParams,
    ) -> Result<ListPetsResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut out: Vec<Pet> = guard
            .pets
            .values()
            .filter(|pet| match &query.0.status {
                Some(statuses) if !statuses.is_empty() => pet
                    .status
                    .as_ref()
                    .is_some_and(|st| statuses.contains(st)),
                _ => true,
            })
            .cloned()
            .collect();
        if let Some(lim) = query.0.limit {
            if lim >= 0 {
                out.truncate(lim as usize);
            }
        }
        Ok(ListPetsResponse::Status200(out))
    }

    fn create_pet(&self, body: Json<NewPet>) -> Result<CreatePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_pet_id += 1;
        let id = guard.next_pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        pet.birth_date = Some("2025-04-10".to_string());
        guard.pets.insert(id, pet.clone());
        Ok(CreatePetResponse::Status201(pet))
    }

    fn get_pet_by_id(
        &self,
        path: Path<GetPetByIdPathParams>,
    ) -> Result<GetPetByIdResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        match guard.pets.get(&path.0.pet_id) {
            Some(p) => Ok(GetPetByIdResponse::Status200(p.clone())),
            None => Ok(GetPetByIdResponse::Status404),
        }
    }

    fn replace_pet(
        &self,
        path: Path<ReplacePetPathParams>,
        body: Json<NewPet>,
    ) -> Result<ReplacePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let id = path.0.pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(ReplacePetResponse::Status200(pet))
    }

    fn delete_pet(
        &self,
        path: Path<DeletePetPathParams>,
        _query: Query<DeletePetQueryParams>,
    ) -> Result<DeletePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.pets.remove(&path.0.pet_id);
        Ok(DeletePetResponse::Status204)
    }

    fn update_pet_status(
        &self,
        path: Path<UpdatePetStatusPathParams>,
        headers: UpdatePetStatusHeaderParams,
        body: Json<PetStatusUpdate>,
    ) -> Result<UpdatePetStatusResponse, ServerError> {
        if headers.if_match.is_empty() {
            return Err(ServerError::bad_request("missing If-Match header"));
        }
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let Some(pet) = guard.pets.get_mut(&path.0.pet_id) else {
            return Err(ServerError::not_found("pet not found"));
        };
        pet.status = Some(body.0.status);
        Ok(UpdatePetStatusResponse::Status200(pet.clone()))
    }
}

impl StoreApi for PetstoreServer {
    fn get_inventory(&self) -> Result<GetInventoryResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut counts: BTreeMap<String, i32> = BTreeMap::new();
        for pet in guard.pets.values() {
            let key = pet
                .status
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            *counts.entry(key).or_insert(0) += 1;
        }
        Ok(GetInventoryResponse::Status200(counts))
    }

    fn place_order(&self, body: Json<Order>) -> Result<PlaceOrderResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_order_id += 1;
        let id = body.0.id.unwrap_or(200 + guard.next_order_id);
        let mut order = body.0;
        order.id = Some(id);
        guard.orders.insert(id, order.clone());
        Ok(PlaceOrderResponse::Status200(order))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = Arc::new(PetstoreServer::default());
    let app = rt_mcp_axum_petstore::router::new(server);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    println!("PORT={port}");
    std::io::stdout().flush()?;
    rt_mcp_axum_petstore::server::serve(listener, app)?;
    Ok(())
}
"#;

    let srv_dir = base_dir.join("server_bin");
    if let Err(e) = fs::create_dir_all(srv_dir.join("src"))
        .and_then(|_| fs::write(base_dir.join("Cargo.toml"), ws_toml))
        .and_then(|_| fs::write(srv_dir.join("Cargo.toml"), srv_toml))
        .and_then(|_| fs::write(srv_dir.join("src/main.rs"), srv_main))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write axum server binary: {e}"),
        };
    }

    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));
    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let build = Command::new("cargo")
        .args(["build", "-p", "rt_mcp_axum_server_bin", "--offline"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .output();
    match build {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let snippet: String = err
                .lines()
                .filter(|l| l.contains("error") || l.contains("-->"))
                .take(10)
                .collect::<Vec<_>>()
                .join(" | ");
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("rust-axum server build failed: {snippet}"),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("cargo build failed: {e}"),
            };
        }
    }

    let server_exe = abs_target.join("debug/rt_mcp_axum_server_bin");
    let mut child = match Command::new(&server_exe)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn rust-axum server: {e}"),
            };
        }
    };

    let port = {
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: "no stdout from rust-axum server".to_string(),
            };
        };
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    };

    let Some(port) = port else {
        let _ = child.kill();
        let _ = child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "rust-axum server failed to report bound port".to_string(),
        };
    };

    let base_url = format!("http://127.0.0.1:{port}");
    let driver_js = r#"
const assert = require('node:assert/strict');
const path = require('node:path');

const [baseUrl, distDir] = process.argv.slice(2);
const { createMcpServer, MCP_PROTOCOL_VERSION } = require(path.resolve(distDir, 'index.js'));

async function main() {
    const mcp = createMcpServer({
        baseUrl,
        bearerToken: 'mcp-live-jwt',
        defaultHeaders: { 'X-MCP-Client': 'openapi-generator-rs-suite12' },
    });

    // 1. JSON-RPC 2.0 initialize handshake
    const initResp = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 1,
        method: 'initialize',
        params: {
            protocolVersion: MCP_PROTOCOL_VERSION,
            clientInfo: { name: 'parity-harness', version: '1.0.0' },
        },
    });
    assert.equal(initResp.jsonrpc, '2.0');
    assert.equal(initResp.id, 1);
    assert.equal(initResp.result.protocolVersion, MCP_PROTOCOL_VERSION);
    assert.ok(initResp.result.capabilities.tools);
    assert.ok(initResp.result.serverInfo.name.includes('petstore'));

    // 2. Notification returns null (no response per JSON-RPC 2.0)
    const notifResp = await mcp.handleRequest({
        jsonrpc: '2.0',
        method: 'notifications/initialized',
    });
    assert.equal(notifResp, null);

    // 3. ping
    const pingResp = await mcp.handleRequest({ jsonrpc: '2.0', id: 2, method: 'ping' });
    assert.deepEqual(pingResp.result, {});

    // 4. tools/list: verify all 8 OpenAPI operations + expanded JSON Schema inputSchema
    const listResp = await mcp.handleRequest({ jsonrpc: '2.0', id: 3, method: 'tools/list' });
    const tools = listResp.result.tools;
    assert.equal(tools.length, 8, `expected 8 MCP tools, got ${tools.length}`);
    const toolByName = Object.fromEntries(tools.map((t) => [t.name, t]));
    for (const expected of [
        'listPets',
        'createPet',
        'getPetById',
        'replacePet',
        'updatePetStatus',
        'deletePet',
        'placeOrder',
        'getInventory',
    ]) {
        assert.ok(toolByName[expected], `missing MCP tool ${expected}`);
        assert.equal(toolByName[expected].inputSchema.type, 'object');
    }
    // Verify `#/models/NewPet` was fully expanded into createPet's inputSchema
    const createSchema = toolByName.createPet.inputSchema;
    assert.deepEqual(createSchema.required, ['newPet']);
    assert.equal(createSchema.properties.newPet.type, 'object');
    assert.ok(createSchema.properties.newPet.properties.name);
    assert.ok(createSchema.properties.newPet.required.includes('name'));

    // 5. tools/call: createPet #1 (POST /pets -> 201)
    const c1 = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 4,
        method: 'tools/call',
        params: {
            name: 'createPet',
            arguments: {
                newPet: {
                    name: 'McpFox',
                    photoUrls: ['https://img.example.com/fox.png'],
                    status: 'available',
                },
            },
        },
    });
    assert.equal(c1.result.isError, false);
    assert.equal(c1.result.content[0].type, 'text');
    const pet1 = JSON.parse(c1.result.content[0].text);
    assert.equal(pet1.id, 1);
    assert.equal(pet1.name, 'McpFox');
    assert.equal(pet1.status, 'available');

    // 6. tools/call: createPet #2 (POST /pets -> 201)
    const c2 = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 5,
        method: 'tools/call',
        params: {
            name: 'createPet',
            arguments: {
                newPet: {
                    name: 'McpOwl',
                    photoUrls: ['https://img.example.com/owl.png'],
                    status: 'pending',
                },
            },
        },
    });
    assert.equal(c2.result.isError, false);
    const pet2 = JSON.parse(c2.result.content[0].text);
    assert.equal(pet2.id, 2);
    assert.equal(pet2.status, 'pending');

    // 7. tools/call: listPets with query & header params (GET /pets?status=available&limit=10)
    const lp = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 6,
        method: 'tools/call',
        params: {
            name: 'listPets',
            arguments: {
                limit: 10,
                status: ['available'],
                xRequestID: '11111111-2222-4333-8444-555555555555',
            },
        },
    });
    assert.equal(lp.result.isError, false);
    const availPets = JSON.parse(lp.result.content[0].text);
    assert.equal(availPets.length, 1);
    assert.equal(availPets[0].name, 'McpFox');

    // 8. tools/call: getPetById (GET /pets/1)
    const gp = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 7,
        method: 'tools/call',
        params: { name: 'getPetById', arguments: { petId: 1 } },
    });
    assert.equal(gp.result.isError, false);
    assert.equal(JSON.parse(gp.result.content[0].text).name, 'McpFox');

    // 9. tools/call: updatePetStatus (PATCH /pets/1 with If-Match header)
    const up = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 8,
        method: 'tools/call',
        params: {
            name: 'updatePetStatus',
            arguments: {
                petId: 1,
                ifMatch: '"etag-mcp-1"',
                petStatusUpdate: { status: 'sold', reason: 'adopted via MCP' },
            },
        },
    });
    assert.equal(up.result.isError, false);
    assert.equal(JSON.parse(up.result.content[0].text).status, 'sold');

    // 10. tools/call: replacePet (PUT /pets/2)
    const rp = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 9,
        method: 'tools/call',
        params: {
            name: 'replacePet',
            arguments: {
                petId: 2,
                newPet: {
                    name: 'McpOwlPrime',
                    photoUrls: ['https://img.example.com/owl2.png'],
                    status: 'available',
                },
            },
        },
    });
    assert.equal(rp.result.isError, false);
    assert.equal(JSON.parse(rp.result.content[0].text).name, 'McpOwlPrime');

    // 11. tools/call: placeOrder (POST /store/orders)
    const po = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 10,
        method: 'tools/call',
        params: {
            name: 'placeOrder',
            arguments: {
                order: { petId: 1, quantity: 1, status: 'placed', complete: false },
            },
        },
    });
    assert.equal(po.result.isError, false);
    const placed = JSON.parse(po.result.content[0].text);
    assert.equal(placed.petId, 1);
    assert.ok(placed.id >= 201);

    // 12. tools/call: getInventory (GET /store/inventory)
    const inv = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 11,
        method: 'tools/call',
        params: { name: 'getInventory', arguments: {} },
    });
    assert.equal(inv.result.isError, false);
    const counts = JSON.parse(inv.result.content[0].text);
    assert.equal(counts.sold, 1);
    assert.equal(counts.available, 1);

    // 13. tools/call: deletePet (DELETE /pets/2?hard=true -> 204)
    const del = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 12,
        method: 'tools/call',
        params: { name: 'deletePet', arguments: { petId: 2, hard: true } },
    });
    assert.equal(del.result.isError, false);
    assert.equal(JSON.parse(del.result.content[0].text).status, 204);

    // 14. tools/call: HTTP 404 returns structured MCP isError=true content (not crash!)
    const nf = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 13,
        method: 'tools/call',
        params: { name: 'getPetById', arguments: { petId: 2 } },
    });
    assert.equal(nf.result.isError, true);
    const errObj = JSON.parse(nf.result.content[0].text);
    assert.equal(errObj.status, 404);

    // 15. tools/call: missing required argument returns structured MCP validation error
    const missing = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 14,
        method: 'tools/call',
        params: { name: 'getPetById', arguments: {} },
    });
    assert.equal(missing.result.isError, true);
    assert.ok(missing.result.content[0].text.includes('Missing required argument'));

    // 16. JSON-RPC 2.0 error codes: unknown tool (-32602), unknown method (-32601), parse error (-32700)
    const unkTool = await mcp.handleRequest({
        jsonrpc: '2.0',
        id: 15,
        method: 'tools/call',
        params: { name: 'doesNotExist', arguments: {} },
    });
    assert.equal(unkTool.error.code, -32602);
    const unkMethod = await mcp.handleRequest({ jsonrpc: '2.0', id: 16, method: 'foo/bar' });
    assert.equal(unkMethod.error.code, -32601);
    const parseErr = JSON.parse(await mcp.handleRawMessage('{not-valid-json'));
    assert.equal(parseErr.error.code, -32700);

    // 17. Newline-delimited stdio transport framing (startStdio with custom McpStdioTransport)
    let onLineCb = null;
    const outLines = [];
    mcp.startStdio({
        onLine(cb) { onLineCb = cb; },
        writeLine(line) { outLines.push(line); },
    });
    onLineCb(JSON.stringify({ jsonrpc: '2.0', id: 's1', method: 'initialize' }));
    onLineCb(JSON.stringify({ jsonrpc: '2.0', id: 's2', method: 'tools/call', params: { name: 'listPets', arguments: {} } }));
    await new Promise((r) => setTimeout(r, 150));
    assert.equal(outLines.length, 2);
    assert.equal(JSON.parse(outLines[0]).id, 's1');
    const stdioPets = JSON.parse(JSON.parse(outLines[1]).result.content[0].text);
    assert.equal(stdioPets.length, 1);
    assert.equal(stdioPets[0].name, 'McpFox');
}

main().catch((err) => {
    console.error(err);
    process.exit(1);
});
"#;
    let driver_path = base_dir.join("mcp_axum_driver.js");
    let _ = fs::write(&driver_path, driver_js);

    let out = Command::new("node")
        .arg(&driver_path)
        .arg(&base_url)
        .arg(&mcp_dist)
        .output();

    let _ = child.kill();
    let _ = child.wait();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 11,
            elapsed_ms,
            detail: "11 live MCP<->HTTP requests verified: generated typescript-mcp-server (initialize, tools/list with expanded JSON Schema, tools/call, error handling & stdio framing) <-> live generated rust-axum server".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!(
                "typescript-mcp-server <-> rust-axum failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to run node MCP driver: {e}"),
        },
    }
}

/// 13th live runtime suite: compiles and runs a generated JDK 21 `java-httpclient` SDK
/// (`java.net.http.HttpClient`, `CompletableFuture<T>` async + sync methods, fluent builder,
/// virtual threads, zero external JARs) calling BOTH a live generated `java-server` AND a live
/// generated `go-server` over real HTTP!
fn run_java_httpclient_java_and_go_servers_live(
    tmp_root: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
    local_javac: bool,
    docker_java_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-java-httpclient<->java+go-servers".to_string();
    let target_label = "java-httpclient<->java-server+go-server".to_string();

    if !local_javac && docker_java_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `javac`/`java` nor Docker Java 21 image available".to_string(),
        };
    }
    if !local_go && docker_go_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `go` nor Docker Go image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-java-httpclient-dual");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let jhc_dir = base_dir.join("java-httpclient");
    let java_srv_dir = base_dir.join("java-server");
    let go_srv_root = base_dir.join("go-server");

    let jhc_opts = GeneratorOptions {
        package_name: Some("org.interop.jhc".to_string()),
        ..GeneratorOptions::default()
    };
    let java_srv_opts = GeneratorOptions {
        package_name: Some("org.interop.jhcsrv".to_string()),
        ..GeneratorOptions::default()
    };
    let mut go_props = BTreeMap::new();
    go_props.insert(
        "moduleName".to_string(),
        "example.com/jhcinterop/petserver".to_string(),
    );
    let go_srv_opts = GeneratorOptions {
        package_name: Some("petserver".to_string()),
        additional_properties: go_props,
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::JavaHttpClient,
        &jhc_opts,
        &jhc_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::JavaServer,
            &java_srv_opts,
            &java_srv_dir,
        )
    })
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::GoServer,
            &go_srv_opts,
            &go_srv_root.join("petserver"),
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    // 1. Write & compile live `java-server`
    let java_srv_main = r#"package org.interop.jhcsrv;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.UUID;
import org.interop.jhcsrv.api.PetApiController;
import org.interop.jhcsrv.api.PetApiService;
import org.interop.jhcsrv.api.StoreApiController;
import org.interop.jhcsrv.api.StoreApiService;
import org.interop.jhcsrv.model.NewPet;
import org.interop.jhcsrv.model.Order;
import org.interop.jhcsrv.model.Pet;
import org.interop.jhcsrv.model.PetStatus;
import org.interop.jhcsrv.model.PetStatusUpdate;

public final class Main {
    private static final class InMemoryPetstore implements PetApiService, StoreApiService {
        private long nextPetId = 0;
        private long nextOrderId = 0;
        private final Map<Long, Pet> pets = new TreeMap<>();
        private final Map<Long, Order> orders = new TreeMap<>();

        @Override
        public synchronized ServerResponse<List<Pet>> listPets(
                Integer limit, List<PetStatus> status, UUID xRequestId, ServerRequest request) {
            List<Pet> out = new ArrayList<>();
            for (Pet p : this.pets.values()) {
                if (status != null && !status.isEmpty()) {
                    if (p.status() == null || !status.contains(p.status())) {
                        continue;
                    }
                }
                out.add(p);
            }
            if (limit != null && limit < out.size()) {
                out = new ArrayList<>(out.subList(0, Math.max(0, limit)));
            }
            return ServerResponse.ok(out);
        }

        @Override
        public synchronized ServerResponse<Pet> createPet(NewPet newPet, ServerRequest request) {
            long id = ++this.nextPetId;
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), id, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(id, pet);
            return ServerResponse.created(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> getPetById(Long petId, ServerRequest request) {
            Pet pet = this.pets.get(petId);
            if (pet == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> replacePet(Long petId, NewPet newPet, ServerRequest request) {
            if (!this.pets.containsKey(petId)) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), petId, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(petId, pet);
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> updatePetStatus(
                Long petId, String ifMatch, PetStatusUpdate body, ServerRequest request) {
            Pet existing = this.pets.get(petId);
            if (existing == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            Pet updated = new Pet(
                existing.birthDate(), existing.category(), existing.id(), existing.name(),
                existing.photoUrls(), body.status(), existing.tags(), existing.weightKg()
            );
            this.pets.put(petId, updated);
            return ServerResponse.ok(updated);
        }

        @Override
        public synchronized ServerResponse<Void> deletePet(Long petId, Boolean hard, ServerRequest request) {
            if (this.pets.remove(petId) == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.noContent();
        }

        @Override
        public synchronized ServerResponse<Map<String, Integer>> getInventory(ServerRequest request) {
            Map<String, Integer> counts = new LinkedHashMap<>();
            for (Pet p : this.pets.values()) {
                if (p.status() != null) {
                    String k = p.status().getValue();
                    counts.put(k, counts.getOrDefault(k, 0) + 1);
                }
            }
            return ServerResponse.ok(counts);
        }

        @Override
        public synchronized ServerResponse<Order> placeOrder(Order order, ServerRequest request) {
            long id = (order.id() != null && order.id() != 0) ? order.id() : ++this.nextOrderId;
            Order saved = new Order(
                order.complete() != null ? order.complete() : Boolean.TRUE,
                id, order.petId(), order.quantity(), order.shipDate(), order.status()
            );
            this.orders.put(id, saved);
            return ServerResponse.ok(saved);
        }
    }

    public static void main(String[] args) throws Exception {
        InMemoryPetstore impl = new InMemoryPetstore();
        ApiRouter router = new ApiRouter(
            new PetApiController(impl),
            new StoreApiController(impl)
        );
        ApiServer server = ApiServer.create("127.0.0.1", 0, router);
        server.start();
        System.out.println("PORT=" + server.port());
        System.out.flush();
        Thread.sleep(600_000L);
    }
}
"#;
    if let Err(e) = fs::write(
        java_srv_dir.join("src/main/java/org/interop/jhcsrv/Main.java"),
        java_srv_main,
    ) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write java-server Main.java: {e}"),
        };
    }

    let java_srv_classes = java_srv_dir.join("classes");
    let _ = fs::create_dir_all(&java_srv_classes);
    let compile_java_dir = |dir: &Path, classes: &Path| -> Result<(), String> {
        let out = if local_javac {
            let mut java_files = Vec::new();
            let mut stack = vec![dir.join("src")];
            while let Some(d) = stack.pop() {
                if let Ok(rd) = fs::read_dir(&d) {
                    for entry in rd.flatten() {
                        let p = entry.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if p.extension().and_then(|s| s.to_str()) == Some("java") {
                            java_files.push(p);
                        }
                    }
                }
            }
            java_files.sort();
            Command::new("javac")
                .args(["-d"])
                .arg(classes)
                .args(&java_files)
                .output()
        } else {
            let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
            let abs_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            let uid_gid = crate::current_uid_gid();
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "none",
                    "--user",
                    &uid_gid,
                    "-v",
                    &format!("{}:/work", abs_dir.display()),
                    img,
                    "sh",
                    "-c",
                    "find /work/src -name '*.java' | sort > /tmp/jsrc.txt && javac -d /work/classes @/tmp/jsrc.txt",
                ])
                .output()
        };
        match out {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr)
                .lines()
                .take(10)
                .collect::<Vec<_>>()
                .join(" | ")),
            Err(e) => Err(format!("failed to run javac: {e}")),
        }
    };

    if let Err(e) = compile_java_dir(&java_srv_dir, &java_srv_classes) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("java-server javac failed: {e}"),
        };
    }

    // 2. Write & compile live `go-server`
    let go_mod = r#"module example.com/jhcinterop/cmd

go 1.22

require example.com/jhcinterop/petserver v0.0.0

replace example.com/jhcinterop/petserver => ./petserver
"#;
    let go_main = r#"package main

import (
	"context"
	"fmt"
	"net"
	"net/http"
	"os"
	"sort"
	"sync"

	"example.com/jhcinterop/petserver"
)

type petstoreImpl struct {
	mu          sync.Mutex
	nextPetID   int64
	nextOrderID int64
	pets        map[int64]petserver.Pet
	orders      map[int64]petserver.Order
}

func newPetstoreImpl() *petstoreImpl {
	return &petstoreImpl{
		pets:   make(map[int64]petserver.Pet),
		orders: make(map[int64]petserver.Order),
	}
}

func (s *petstoreImpl) ListPets(_ context.Context, params petserver.ListPetsParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	ids := make([]int64, 0, len(s.pets))
	for id := range s.pets {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })
	out := make([]petserver.Pet, 0, len(ids))
	for _, id := range ids {
		p := s.pets[id]
		if len(params.Status) > 0 {
			matched := false
			for _, want := range params.Status {
				if p.Status != nil && *p.Status == want {
					matched = true
					break
				}
			}
			if !matched {
				continue
			}
		}
		out = append(out, p)
	}
	if params.Limit != nil && int(*params.Limit) < len(out) {
		out = out[:int(*params.Limit)]
	}
	return petserver.ListPets200Response(out), nil
}

func (s *petstoreImpl) CreatePet(_ context.Context, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.nextPetID++
	id := s.nextPetID
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	photos := body.PhotoUrls
	if photos == nil {
		photos = []string{}
	}
	pet := petserver.Pet{
		Id:        id,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: photos,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[id] = pet
	return petserver.CreatePet201Response(pet), nil
}

func (s *petstoreImpl) GetPetById(_ context.Context, params petserver.GetPetByIdParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	return petserver.GetPetById200Response(pet), nil
}

func (s *petstoreImpl) ReplacePet(_ context.Context, params petserver.ReplacePetParams, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.pets[params.PetId]; !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	pet := petserver.Pet{
		Id:        params.PetId,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: body.PhotoUrls,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[params.PetId] = pet
	return petserver.ReplacePet200Response(pet), nil
}

func (s *petstoreImpl) UpdatePetStatus(_ context.Context, params petserver.UpdatePetStatusParams, body petserver.PetStatusUpdate) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	st := body.Status
	pet.Status = &st
	s.pets[params.PetId] = pet
	return petserver.UpdatePetStatus200Response(pet), nil
}

func (s *petstoreImpl) DeletePet(_ context.Context, params petserver.DeletePetParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.pets[params.PetId]; !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	delete(s.pets, params.PetId)
	return petserver.DeletePet204Response(), nil
}

func (s *petstoreImpl) GetInventory(_ context.Context) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	counts := make(map[string]int32)
	for _, p := range s.pets {
		if p.Status != nil {
			counts[string(*p.Status)]++
		}
	}
	return petserver.GetInventory200Response(counts), nil
}

func (s *petstoreImpl) PlaceOrder(_ context.Context, body petserver.Order) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	id := int64(0)
	if body.Id != nil {
		id = *body.Id
	}
	if id == 0 {
		s.nextOrderID++
		id = s.nextOrderID
	}
	body.Id = &id
	s.orders[id] = body
	return petserver.PlaceOrder200Response(body), nil
}

func main() {
	impl := newPetstoreImpl()
	mux := petserver.NewRouter(
		petserver.NewPetAPIController(impl),
		petserver.NewStoreAPIController(impl),
	)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		fmt.Fprintf(os.Stderr, "listen failed: %v\n", err)
		os.Exit(1)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	fmt.Printf("PORT=%d\n", port)
	_ = os.Stdout.Sync()
	if err := http.Serve(ln, mux); err != nil {
		fmt.Fprintf(os.Stderr, "serve failed: %v\n", err)
		os.Exit(1)
	}
}
"#;
    if let Err(e) = fs::write(go_srv_root.join("go.mod"), go_mod)
        .and_then(|_| fs::write(go_srv_root.join("main.go"), go_main))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write go-server harness: {e}"),
        };
    }

    let go_bin_name = if cfg!(windows) {
        "go_jhc_server.exe"
    } else {
        "go_jhc_server"
    };
    let go_bin_path = go_srv_root.join(go_bin_name);
    let go_build = if local_go {
        Command::new("go")
            .args(["build", "-o", go_bin_name, "."])
            .current_dir(&go_srv_root)
            .env("CGO_ENABLED", "0")
            .output()
    } else {
        let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
        let abs_dir = fs::canonicalize(&go_srv_root).unwrap_or_else(|_| go_srv_root.clone());
        let uid_gid = crate::current_uid_gid();
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                &uid_gid,
                "-e",
                "CGO_ENABLED=0",
                "-e",
                "GOCACHE=/tmp/go-build",
                "-e",
                "GOPATH=/tmp/go",
                "-v",
                &format!("{}:/work", abs_dir.display()),
                "-w",
                "/work",
                img,
                "go",
                "build",
                "-o",
                go_bin_name,
                ".",
            ])
            .output()
    };
    match go_build {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!(
                    "go-server build failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to build go-server: {e}"),
            };
        }
    }

    // 3. Write & compile the JDK 21 `java-httpclient` driver
    let driver_java = r#"package org.interop.jhc;

import java.time.Duration;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;
import org.interop.jhc.api.PetApi;
import org.interop.jhc.api.StoreApi;
import org.interop.jhc.model.NewPet;
import org.interop.jhc.model.Order;
import org.interop.jhc.model.Pet;
import org.interop.jhc.model.PetStatus;
import org.interop.jhc.model.PetStatusUpdate;

public final class HttpClientInteropDriver {
    private static void check(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError(msg);
        }
    }

    private static void verifyAgainstServer(String label, String baseUrl) throws Exception {
        try (ApiClient client = ApiClient.builder()
                .basePath(baseUrl)
                .bearerToken("jdk21-live-token")
                .apiKey("X-API-Key", "jdk21-api-key")
                .basicAuth("alice", "s3cr3t")
                .defaultHeader("X-SDK", "java-httpclient-jdk21")
                .connectTimeout(Duration.ofSeconds(10))
                .requestTimeout(Duration.ofSeconds(15))
                .useVirtualThreads()
                .build()) {
            PetApi petApi = new PetApi(client);
            StoreApi storeApi = new StoreApi(client);

            // 1. Async createPetWithHttpInfoAsync (POST /pets -> 201)
            ApiResponse<Pet> c1Resp = petApi.createPetWithHttpInfoAsync(
                new NewPet(null, "JavaDuck-" + label, List.of("https://img.example.com/duck.png"), PetStatus.AVAILABLE, null)
            ).join();
            check(c1Resp.statusCode() == 201, label + ": expected 201, got " + c1Resp.statusCode());
            Pet p1 = c1Resp.data();
            check(p1 != null && p1.id() == 1L && ("JavaDuck-" + label).equals(p1.name()), label + ": bad pet #1");

            // 2. Async createPetAsync (POST /pets -> 201)
            Pet p2 = petApi.createPetAsync(
                new NewPet(null, "JavaCat-" + label, List.of("https://img.example.com/cat.png"), PetStatus.PENDING, null)
            ).join();
            check(p2 != null && p2.id() == 2L && p2.status() == PetStatus.PENDING, label + ": bad pet #2");

            // 3, 4, 5. Parallel CompletableFuture.allOf: listPetsWithHttpInfoAsync + getPetByIdAsync + getInventoryAsync
            CompletableFuture<ApiResponse<List<Pet>>> listF = petApi.listPetsWithHttpInfoAsync(
                10, List.of(PetStatus.AVAILABLE), UUID.randomUUID()
            );
            CompletableFuture<Pet> getF = petApi.getPetByIdAsync(1L);
            CompletableFuture<Map<String, Integer>> invF = storeApi.getInventoryAsync();
            CompletableFuture.allOf(listF, getF, invF).join();

            ApiResponse<List<Pet>> listResp = listF.join();
            check(listResp.statusCode() == 200 && listResp.data().size() == 1, label + ": filtered list failed");
            check(getF.join().name().equals("JavaDuck-" + label), label + ": getPetByIdAsync mismatch");
            Map<String, Integer> inv = invF.join();
            check(Integer.valueOf(1).equals(inv.get("available")) && Integer.valueOf(1).equals(inv.get("pending")),
                label + ": inventory mismatch: " + inv);

            // 6. Sync updatePetStatus (PATCH /pets/1 with If-Match)
            Pet patched = petApi.updatePetStatus(1L, "\"etag-1\"", new PetStatusUpdate("adopted", PetStatus.SOLD));
            check(patched.status() == PetStatus.SOLD, label + ": patch status failed");

            // 7. Sync replacePet (PUT /pets/2)
            Pet replaced = petApi.replacePet(
                2L,
                new NewPet(null, "JavaCatPrime-" + label, List.of("https://img.example.com/cat2.png"), PetStatus.AVAILABLE, null)
            );
            check(("JavaCatPrime-" + label).equals(replaced.name()) && replaced.status() == PetStatus.AVAILABLE,
                label + ": replacePet failed");

            // 8. Async placeOrderAsync (POST /store/orders)
            Order placed = storeApi.placeOrderAsync(
                new Order(Boolean.FALSE, null, 1L, 2, null, Order.OrderStatusEnum.PLACED)
            ).join();
            check(placed != null && placed.id() != null && placed.petId() == 1L, label + ": placeOrderAsync failed");

            // 9. Sync deletePet (DELETE /pets/2?hard=true -> 204)
            petApi.deletePet(2L, Boolean.TRUE);

            // 10. Async 404 error propagation (CompletableFuture completes exceptionally with ApiException(404))
            boolean gotAsync404 = false;
            try {
                petApi.getPetByIdAsync(2L).join();
            } catch (CompletionException ce) {
                Throwable cause = ce.getCause();
                while (cause instanceof CompletionException && cause.getCause() != null) {
                    cause = cause.getCause();
                }
                if (cause instanceof ApiException ae && ae.getStatusCode() == 404) {
                    gotAsync404 = true;
                } else {
                    throw new AssertionError(label + ": unexpected async error: " + cause);
                }
            }
            check(gotAsync404, label + ": expected async 404 ApiException");
        }
    }

    public static void main(String[] args) throws Exception {
        check(args.length == 2, "expected <javaServerUrl> <goServerUrl>");
        verifyAgainstServer("java-server", args[0]);
        verifyAgainstServer("go-server", args[1]);
        System.out.println("OK_DUAL_INTEROP");
    }
}
"#;
    if let Err(e) = fs::write(
        jhc_dir.join("src/main/java/org/interop/jhc/HttpClientInteropDriver.java"),
        driver_java,
    ) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write HttpClientInteropDriver.java: {e}"),
        };
    }

    let jhc_classes = jhc_dir.join("classes");
    let _ = fs::create_dir_all(&jhc_classes);
    if let Err(e) = compile_java_dir(&jhc_dir, &jhc_classes) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("java-httpclient javac failed: {e}"),
        };
    }

    // 4. Spawn live `java-server`
    let java_container_name = format!("oapi-jhc-javasrv-{}", std::process::id());
    let mut java_child = if local_javac {
        match Command::new("java")
            .args(["-cp"])
            .arg(&java_srv_classes)
            .arg("org.interop.jhcsrv.Main")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn java-server: {e}"),
                };
            }
        }
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_dir = fs::canonicalize(&java_srv_dir).unwrap_or_else(|_| java_srv_dir.clone());
        match Command::new("docker")
            .args([
                "run",
                "--rm",
                "--name",
                &java_container_name,
                "--network",
                "host",
                "-v",
                &format!("{}:/work:ro", abs_dir.display()),
                img,
                "java",
                "-cp",
                "/work/classes",
                "org.interop.jhcsrv.Main",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn docker java-server: {e}"),
                };
            }
        }
    };

    let stop_java = |c: &mut std::process::Child| {
        if !local_javac {
            let _ = Command::new("docker")
                .args(["rm", "-f", &java_container_name])
                .output();
        }
        let _ = c.kill();
        let _ = c.wait();
    };

    let java_port = java_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(java_port) = java_port else {
        stop_java(&mut java_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "java-server failed to report bound port".to_string(),
        };
    };

    // 5. Spawn live `go-server`
    let mut go_child = match Command::new(&go_bin_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            stop_java(&mut java_child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn go-server binary: {e}"),
            };
        }
    };

    let go_port = go_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(go_port) = go_port else {
        let _ = go_child.kill();
        let _ = go_child.wait();
        stop_java(&mut java_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "go-server failed to report bound port".to_string(),
        };
    };

    let java_url = format!("http://127.0.0.1:{java_port}");
    let go_url = format!("http://127.0.0.1:{go_port}");

    // 6. Execute JDK 21 `java-httpclient` driver against BOTH live servers!
    let run_out = if local_javac {
        Command::new("java")
            .args(["-cp"])
            .arg(&jhc_classes)
            .arg("org.interop.jhc.HttpClientInteropDriver")
            .arg(&java_url)
            .arg(&go_url)
            .output()
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_jhc = fs::canonicalize(&jhc_dir).unwrap_or_else(|_| jhc_dir.clone());
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "host",
                "-v",
                &format!("{}:/work:ro", abs_jhc.display()),
                img,
                "java",
                "-cp",
                "/work/classes",
                "org.interop.jhc.HttpClientInteropDriver",
                &java_url,
                &go_url,
            ])
            .output()
    };

    let _ = go_child.kill();
    let _ = go_child.wait();
    stop_java(&mut java_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match run_out {
        Ok(o) if o.status.success() => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: 20,
            elapsed_ms,
            detail: "20 live JDK 21 requests verified (10 vs java-server + 10 vs go-server): generated java-httpclient async CompletableFuture + virtual threads + sync API (POST/GET/parallel allOf/PATCH/PUT/DELETE/404)".to_string(),
        },
        Ok(o) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!(
                "java-httpclient dual-server interop failed: {} {}",
                String::from_utf8_lossy(&o.stdout).trim(),
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("failed to execute java-httpclient driver: {e}"),
        },
    }
}

/// 14th live runtime suite: boots a generated zero-dependency Python 3.12+
/// `python-stdlib-server` (`http.server.ThreadingHTTPServer`) on ephemeral `127.0.0.1:0`
/// and drives it LIVE over HTTP from generated `java-httpclient` (JDK 21), `typescript-fetch`,
/// and `go` clients sequentially against the same shared server state!
fn run_python_stdlib_server_interop_live(
    tmp_root: &Path,
    tsc: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
    local_javac: bool,
    docker_java_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-python-stdlib-server<->clients".to_string();
    let target_label = "python-stdlib-server<->java-httpclient+ts+go".to_string();

    if !local_javac && docker_java_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "neither local javac nor Docker Java 21 image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-python-stdlib-server");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let py_srv_dir = base_dir.join("py-srv");
    let jhc_dir = base_dir.join("java-httpclient");
    let ts_src = base_dir.join("ts-src");
    let ts_dist = base_dir.join("ts-dist");
    let go_client_dir = base_dir.join("go-client");

    let py_srv_opts = GeneratorOptions::default();
    let mut jhc_props = BTreeMap::new();
    jhc_props.insert(
        "invokerPackage".to_string(),
        "org.interop.pystdlib".to_string(),
    );
    let jhc_opts = GeneratorOptions {
        additional_properties: jhc_props,
        ..GeneratorOptions::default()
    };
    let mut go_props = BTreeMap::new();
    go_props.insert(
        "goModule".to_string(),
        "example.com/pystdlibinterop/petclient".to_string(),
    );
    let go_opts = GeneratorOptions {
        package_name: Some("petclient".to_string()),
        additional_properties: go_props,
        ..GeneratorOptions::default()
    };
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::PythonStdlibServer,
        &py_srv_opts,
        &py_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::JavaHttpClient,
            &jhc_opts,
            &jhc_dir,
        )
    })
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptFetch,
            &default_opts,
            &ts_src,
        )
    })
    .and_then(|_| compile_ts_to_cjs(&ts_src, &ts_dist, tsc))
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::Go,
            &go_opts,
            &go_client_dir.join("petclient"),
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen/compile setup failed: {e}"),
        };
    }

    // 1. Write the live Python 3.12 stdlib HTTP server implementing generated handler interfaces
    let py_server_main = r#"from __future__ import annotations
import sys
import threading

sys.path.insert(0, sys.argv[1])

from openapi_server import (
    HttpError,
    NewPet,
    NotFoundError,
    Order,
    Pet,
    PetApiHandler,
    PetStatus,
    PetStatusUpdate,
    Response,
    StoreApiHandler,
    build_router,
    create_server,
)


class InMemoryPetstore(PetApiHandler, StoreApiHandler):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._next_pet_id = 0
        self._next_order_id = 0
        self._pets: dict[int, Pet] = {}
        self._orders: dict[int, Order] = {}

    def list_pets(self, limit=None, status=None, x_request_id=None):
        with self._lock:
            pets = [self._pets[k] for k in sorted(self._pets.keys())]
            if status:
                allowed = {s.value if hasattr(s, "value") else str(s) for s in status}
                pets = [
                    p
                    for p in pets
                    if p.status is not None
                    and (p.status.value if hasattr(p.status, "value") else str(p.status))
                    in allowed
                ]
            if limit is not None and limit >= 0:
                pets = pets[:limit]
            return pets

    def create_pet(self, new_pet: NewPet):
        with self._lock:
            self._next_pet_id += 1
            pid = self._next_pet_id
            pet = Pet(
                id=pid,
                name=new_pet.name,
                photo_urls=list(new_pet.photo_urls) if new_pet.photo_urls is not None else [],
                category=new_pet.category,
                tags=new_pet.tags,
                status=new_pet.status if new_pet.status is not None else PetStatus.AVAILABLE,
            )
            self._pets[pid] = pet
            return Response.json(pet, status=201)

    def get_pet_by_id(self, pet_id: int):
        with self._lock:
            pet = self._pets.get(pet_id)
            if pet is None:
                raise NotFoundError(f"pet {pet_id} not found")
            return pet

    def replace_pet(self, pet_id: int, new_pet: NewPet):
        with self._lock:
            if pet_id not in self._pets:
                raise NotFoundError(f"pet {pet_id} not found")
            pet = Pet(
                id=pet_id,
                name=new_pet.name,
                photo_urls=list(new_pet.photo_urls) if new_pet.photo_urls is not None else [],
                category=new_pet.category,
                tags=new_pet.tags,
                status=new_pet.status if new_pet.status is not None else PetStatus.AVAILABLE,
            )
            self._pets[pet_id] = pet
            return pet

    def update_pet_status(self, pet_id: int, if_match: str, pet_status_update: PetStatusUpdate):
        if not if_match:
            raise HttpError(400, "missing If-Match header", code="bad_request")
        with self._lock:
            pet = self._pets.get(pet_id)
            if pet is None:
                raise NotFoundError(f"pet {pet_id} not found")
            pet.status = pet_status_update.status
            return pet

    def delete_pet(self, pet_id: int, hard=None):
        with self._lock:
            if pet_id not in self._pets:
                raise NotFoundError(f"pet {pet_id} not found")
            del self._pets[pet_id]
            return Response.no_content()

    def get_inventory(self):
        with self._lock:
            counts: dict[str, int] = {}
            for p in self._pets.values():
                if p.status is not None:
                    key = p.status.value if hasattr(p.status, "value") else str(p.status)
                    counts[key] = counts.get(key, 0) + 1
            return counts

    def place_order(self, order: Order):
        with self._lock:
            self._next_order_id += 1
            oid = order.id if order.id else self._next_order_id
            saved = Order(
                id=oid,
                pet_id=order.pet_id,
                quantity=order.quantity,
                status=order.status,
                complete=order.complete if order.complete is not None else True,
                ship_date=order.ship_date,
            )
            self._orders[oid] = saved
            return saved


store = InMemoryPetstore()
router = build_router(pet=store, store=store)
server = create_server(router, host="127.0.0.1", port=0, quiet=True)
print(f"PORT={server.port}", flush=True)
try:
    server.serve_forever()
except KeyboardInterrupt:
    pass
finally:
    server.server_close()
"#;
    let py_server_script = base_dir.join("run_py_server.py");
    if let Err(e) = fs::write(&py_server_script, py_server_main) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write run_py_server.py: {e}"),
        };
    }

    // 2. Write & compile JDK 21 `java-httpclient` client driver (7 requests)
    let jhc_driver = r#"package org.interop.pystdlib;

import java.time.Duration;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.concurrent.CompletableFuture;
import org.interop.pystdlib.api.PetApi;
import org.interop.pystdlib.api.StoreApi;
import org.interop.pystdlib.model.NewPet;
import org.interop.pystdlib.model.Order;
import org.interop.pystdlib.model.Pet;
import org.interop.pystdlib.model.PetStatus;
import org.interop.pystdlib.model.PetStatusUpdate;

public final class PyServerJavaDriver {
    private static void check(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError(msg);
        }
    }

    public static void main(String[] args) throws Exception {
        check(args.length == 1, "expected <baseUrl>");
        try (ApiClient client = ApiClient.builder()
                .basePath(args[0])
                .bearerToken("py-stdlib-live-token")
                .connectTimeout(Duration.ofSeconds(10))
                .requestTimeout(Duration.ofSeconds(15))
                .useVirtualThreads()
                .build()) {
            PetApi petApi = new PetApi(client);
            StoreApi storeApi = new StoreApi(client);

            // 1. Async POST /pets -> 201
            ApiResponse<Pet> c1 = petApi.createPetWithHttpInfoAsync(
                new NewPet(null, "PyDuck", List.of("https://img.example.com/duck.png"), PetStatus.AVAILABLE, null)
            ).join();
            check(c1.statusCode() == 201 && c1.data().id() == 1L && "PyDuck".equals(c1.data().name()), "create pet 1 failed");

            // 2. Async POST /pets -> 201
            Pet p2 = petApi.createPetAsync(
                new NewPet(null, "PyCat", List.of("https://img.example.com/cat.png"), PetStatus.PENDING, null)
            ).join();
            check(p2.id() == 2L && p2.status() == PetStatus.PENDING, "create pet 2 failed");

            // 3, 4, 5. Parallel CompletableFuture.allOf: listPets + getPetById + getInventory
            CompletableFuture<ApiResponse<List<Pet>>> listF = petApi.listPetsWithHttpInfoAsync(
                10, List.of(PetStatus.AVAILABLE), UUID.randomUUID()
            );
            CompletableFuture<Pet> getF = petApi.getPetByIdAsync(1L);
            CompletableFuture<Map<String, Integer>> invF = storeApi.getInventoryAsync();
            CompletableFuture.allOf(listF, getF, invF).join();

            check(listF.join().statusCode() == 200 && listF.join().data().size() == 1, "filtered list failed");
            check("PyDuck".equals(getF.join().name()), "getPetById(1) mismatch");
            Map<String, Integer> inv = invF.join();
            check(Integer.valueOf(1).equals(inv.get("available")) && Integer.valueOf(1).equals(inv.get("pending")),
                "inventory mismatch: " + inv);

            // 6. Sync PATCH /pets/1 -> sold
            Pet patched = petApi.updatePetStatus(1L, "\"etag-py-1\"", new PetStatusUpdate("adopted", PetStatus.SOLD));
            check(patched.status() == PetStatus.SOLD, "patch pet 1 failed");

            // 7. Async POST /store/orders
            Order order = storeApi.placeOrderAsync(
                new Order(Boolean.FALSE, null, 1L, 1, null, Order.OrderStatusEnum.PLACED)
            ).join();
            check(order.id() != null && order.petId() == 1L, "placeOrder failed");
            System.out.println("OK_JAVA_PY_STDLIB");
        }
    }
}
"#;
    if let Err(e) = fs::write(
        jhc_dir.join("src/main/java/org/interop/pystdlib/PyServerJavaDriver.java"),
        jhc_driver,
    ) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write PyServerJavaDriver.java: {e}"),
        };
    }

    let jhc_classes = jhc_dir.join("classes");
    let _ = fs::create_dir_all(&jhc_classes);
    let javac_res: Result<(), String> = if local_javac {
        let mut java_files = Vec::new();
        collect_files_with_ext_rt(&jhc_dir, "java", &mut java_files);
        java_files.sort();
        Command::new("javac")
            .args(["-d"])
            .arg(&jhc_classes)
            .args(&java_files)
            .output()
            .map_err(|e| e.to_string())
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
                }
            })
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_dir = fs::canonicalize(&jhc_dir).unwrap_or_else(|_| jhc_dir.clone());
        let uid_gid = crate::current_uid_gid();
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "none",
                "-u",
                &uid_gid,
                "-v",
                &format!("{}:/work", abs_dir.display()),
                img,
                "sh",
                "-c",
                "mkdir -p /work/classes && find /work/src -name '*.java' | sort > /tmp/js.txt && javac -d /work/classes @/tmp/js.txt",
            ])
            .output()
            .map_err(|e| e.to_string())
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
                }
            })
    };
    if let Err(e) = javac_res {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("java-httpclient javac failed: {e}"),
        };
    }

    // 3. Boot the live Python 3.12 stdlib HTTP server on ephemeral 127.0.0.1:0
    let mut py_child = match Command::new("python3")
        .arg(&py_server_script)
        .arg(&py_srv_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn python-stdlib-server: {e}"),
            };
        }
    };

    let stop_py = |c: &mut std::process::Child| {
        let _ = c.kill();
        let _ = c.wait();
    };

    let py_port = py_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(py_port) = py_port else {
        stop_py(&mut py_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "python-stdlib-server failed to report bound port".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{py_port}");

    // Client 1: JDK 21 `java-httpclient` (7 requests)
    let java_out = if local_javac {
        Command::new("java")
            .args(["-cp"])
            .arg(&jhc_classes)
            .arg("org.interop.pystdlib.PyServerJavaDriver")
            .arg(&base_url)
            .output()
    } else {
        let img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
        let abs_jhc = fs::canonicalize(&jhc_dir).unwrap_or_else(|_| jhc_dir.clone());
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "host",
                "-v",
                &format!("{}:/work:ro", abs_jhc.display()),
                img,
                "java",
                "-cp",
                "/work/classes",
                "org.interop.pystdlib.PyServerJavaDriver",
                &base_url,
            ])
            .output()
    };
    if let Err(e) = java_out
        .map_err(|e| format!("failed to execute java-httpclient driver: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "java-httpclient <-> python-stdlib-server failed: {} {}",
                    String::from_utf8_lossy(&o.stdout).trim(),
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_py(&mut py_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    let mut verified_total = 7usize;

    // Client 2: Generated `typescript-fetch` hitting the SAME live Python stdlib server (5 requests)
    let ts_driver = r#"
const assert = require('node:assert/strict');
const path = require('node:path');
const baseUrl = process.argv[2];
const distDir = process.argv[3];

(async () => {
    const sdk = require(path.resolve(distDir, 'index.js'));
    const cfg = new sdk.Configuration({ basePath: baseUrl });
    const petApi = new sdk.PetApi(cfg);

    // 8. Read pet #1 created & patched to sold by Java 21 client
    const duck = await petApi.getPetById({ petId: 1 });
    assert.equal(duck.id, 1);
    assert.equal(duck.name, 'PyDuck');
    assert.equal(duck.status, 'sold');

    // 9. Create pet #3 from TypeScript client
    const fox = await petApi.createPet({
        newPet: { name: 'TsFox', photoUrls: ['https://img.example.com/fox.png'], status: 'available' }
    });
    assert.equal(fox.id, 3);
    assert.equal(fox.name, 'TsFox');

    // 10. Filtered listPets(status=['available']) returns only TsFox
    const avail = await petApi.listPets({ status: ['available'] });
    assert.equal(avail.length, 1);
    assert.equal(avail[0].name, 'TsFox');

    // 11. PUT /pets/2 replaces PyCat with PyCatPrime (available)
    const replaced = await petApi.replacePet({
        petId: 2,
        newPet: { name: 'PyCatPrime', photoUrls: ['https://img.example.com/cat2.png'], status: 'available' }
    });
    assert.equal(replaced.id, 2);
    assert.equal(replaced.name, 'PyCatPrime');
    assert.equal(replaced.status, 'available');

    // 12. Verify Python stdlib JSON validation rejects missing required `name` with 400
    const badRes = await fetch(`${baseUrl}/pets`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ photoUrls: [] }),
    });
    assert.equal(badRes.status, 400);
    const badJson = await badRes.json();
    assert.equal(badJson.code, 'validation_error');
})().catch((err) => {
    console.error(err);
    process.exit(1);
});
"#;
    let ts_driver_path = base_dir.join("ts_driver.js");
    let _ = fs::write(&ts_driver_path, ts_driver);
    let ts_out = Command::new("node")
        .arg(&ts_driver_path)
        .arg(&base_url)
        .arg(&ts_dist)
        .output();
    if let Err(e) = ts_out
        .map_err(|e| format!("failed to run node typescript-fetch driver: {e}"))
        .and_then(|o| {
            if o.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "typescript-fetch <-> python-stdlib-server failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ))
            }
        })
    {
        stop_py(&mut py_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: verified_total,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }
    verified_total += 5;

    // Client 3: Generated `go` client hitting the SAME live Python stdlib server (4 requests)
    if local_go || docker_go_img.is_some() {
        let go_mod = r#"module example.com/pystdlibinterop/runner

go 1.21

require example.com/pystdlibinterop/petclient v0.0.0

replace example.com/pystdlibinterop/petclient => ./petclient
"#;
        let go_test = r#"package runner_test

import (
	"context"
	"os"
	"testing"

	"example.com/pystdlibinterop/petclient"
)

func TestGoClientAgainstPythonStdlibServer(t *testing.T) {
	baseURL := os.Getenv("PY_STDLIB_SRV_URL")
	if baseURL == "" {
		t.Fatal("PY_STDLIB_SRV_URL not set")
	}
	ctx := context.Background()
	cfg := petclient.NewConfiguration()
	cfg.Servers = []petclient.ServerConfiguration{{URL: baseURL}}
	client := petclient.NewAPIClient(cfg)

	// 13. Read pet #3 created by TypeScript client
	fox, resp, err := client.PetAPI.GetPetById(ctx, 3).Execute()
	if err != nil || resp.StatusCode != 200 || fox.Name != "TsFox" || fox.GetStatus() != petclient.PET_STATUS_AVAILABLE {
		t.Fatalf("GetPetById(3) failed: status=%v err=%v pet=%+v", resp, err, fox)
	}

	// 14. Inventory reflects Java + TS mutations: sold=1, available=2
	inv, resp, err := client.StoreAPI.GetInventory(ctx).Execute()
	if err != nil || resp.StatusCode != 200 || inv["sold"] != 1 || inv["available"] != 2 {
		t.Fatalf("GetInventory failed: status=%v err=%v inv=%+v", resp, err, inv)
	}

	// 15. DELETE /pets/3?hard=true -> 204 No Content
	resp, err = client.PetAPI.DeletePet(ctx, 3).Hard(true).Execute()
	if err != nil || resp.StatusCode != 204 {
		t.Fatalf("DeletePet(3) failed: status=%v err=%v", resp, err)
	}

	// 16. GET /pets/3 -> 404 Not Found
	_, resp, err = client.PetAPI.GetPetById(ctx, 3).Execute()
	if err == nil || resp == nil || resp.StatusCode != 404 {
		t.Fatalf("expected 404 after delete, got resp=%v err=%v", resp, err)
	}
}
"#;
        let _ = fs::write(go_client_dir.join("go.mod"), go_mod);
        let _ = fs::write(go_client_dir.join("interop_test.go"), go_test);

        let go_out = if local_go {
            Command::new("go")
                .args(["test", "-v", "-count=1", "."])
                .current_dir(&go_client_dir)
                .env("PY_STDLIB_SRV_URL", &base_url)
                .output()
        } else {
            let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
            let abs_dir =
                fs::canonicalize(&go_client_dir).unwrap_or_else(|_| go_client_dir.clone());
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "-e",
                    &format!("PY_STDLIB_SRV_URL={base_url}"),
                    "-e",
                    "GOCACHE=/tmp/go-build",
                    "-e",
                    "GOPATH=/tmp/go",
                    "-v",
                    &format!("{}:/work:ro", abs_dir.display()),
                    "-w",
                    "/work",
                    img,
                    "go",
                    "test",
                    "-v",
                    "-count=1",
                    ".",
                ])
                .output()
        };
        if let Err(e) = go_out
            .map_err(|e| format!("failed to run go client against python-stdlib-server: {e}"))
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "go client <-> python-stdlib-server failed: {} {}",
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ))
                }
            })
        {
            stop_py(&mut py_child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: verified_total,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: e,
            };
        }
        verified_total += 4;
    }

    stop_py(&mut py_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    RuntimeTestResult {
        suite,
        target: target_label,
        passed: true,
        requests_verified: verified_total,
        elapsed_ms,
        detail: format!(
            "{verified_total} live cross-language requests verified: generated zero-dep Python 3.12+ ThreadingHTTPServer (regex routing + dataclass/TypedDict validation + 400/404 errors) <-> generated java-httpclient (JDK 21), typescript-fetch, and go clients"
        ),
    }
}

/// 15th live runtime suite: compiles BOTH the generated `rust-cli` standalone binary AND a
/// generated `rust-axum` HTTP server offline, boots the live `rust-axum` server, and invokes
/// the compiled `rust-cli` binary as a real subprocess (`create` -> `list` -> `get` -> `patch`
/// -> `delete` -> `404` non-zero exit code)!
fn run_rust_cli_rust_axum_live(tmp_root: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-rust-cli<->rust-axum".to_string();
    let target_label = "rust-cli<->rust-axum".to_string();

    let base_dir = tmp_root.join("interop-rust-cli-axum");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let axum_dir = base_dir.join("axum_petstore");
    let cli_dir = base_dir.join("petstore_cli");
    let srv_bin_dir = base_dir.join("server_bin");

    let axum_opts = GeneratorOptions {
        package_name: Some("rt_cli_axum_petstore".to_string()),
        ..GeneratorOptions::default()
    };
    let cli_opts = GeneratorOptions {
        package_name: Some("rt_petstore_cli".to_string()),
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::RustAxum,
        &axum_opts,
        &axum_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::RustCli,
            &cli_opts,
            &cli_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let ws_toml = r#"[workspace]
resolver = "2"
members = [
    "axum_petstore",
    "server_bin",
    "petstore_cli",
]
"#;
    let srv_toml = r#"[package]
name = "rt_cli_axum_server_bin"
version = "0.1.0"
edition = "2021"

[dependencies]
rt_cli_axum_petstore = { path = "../axum_petstore" }
"#;
    let srv_main = r#"#![forbid(unsafe_code)]

use rt_cli_axum_petstore::apis::pet_api::{
    CreatePetResponse, DeletePetPathParams, DeletePetQueryParams, DeletePetResponse,
    GetPetByIdPathParams, GetPetByIdResponse, ListPetsHeaderParams, ListPetsQueryParams,
    ListPetsResponse, PetApi, ReplacePetPathParams, ReplacePetResponse,
    UpdatePetStatusHeaderParams, UpdatePetStatusPathParams, UpdatePetStatusResponse,
};
use rt_cli_axum_petstore::apis::store_api::{
    GetInventoryResponse, PlaceOrderResponse, StoreApi,
};
use rt_cli_axum_petstore::models::{NewPet, Order, Pet, PetStatus, PetStatusUpdate};
use rt_cli_axum_petstore::server::{Json, Path, Query, ServerError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct StoreState {
    next_pet_id: i64,
    next_order_id: i64,
    pets: BTreeMap<i64, Pet>,
    orders: BTreeMap<i64, Order>,
}

#[derive(Default)]
struct PetstoreServer {
    state: Mutex<StoreState>,
}

impl PetApi for PetstoreServer {
    fn list_pets(
        &self,
        query: Query<ListPetsQueryParams>,
        _headers: ListPetsHeaderParams,
    ) -> Result<ListPetsResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut out: Vec<Pet> = guard
            .pets
            .values()
            .filter(|pet| match &query.0.status {
                Some(statuses) if !statuses.is_empty() => pet
                    .status
                    .as_ref()
                    .is_some_and(|st| statuses.contains(st)),
                _ => true,
            })
            .cloned()
            .collect();
        if let Some(lim) = query.0.limit {
            if lim >= 0 {
                out.truncate(lim as usize);
            }
        }
        Ok(ListPetsResponse::Status200(out))
    }

    fn create_pet(&self, body: Json<NewPet>) -> Result<CreatePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_pet_id += 1;
        let id = guard.next_pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(CreatePetResponse::Status201(pet))
    }

    fn get_pet_by_id(
        &self,
        path: Path<GetPetByIdPathParams>,
    ) -> Result<GetPetByIdResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        match guard.pets.get(&path.0.pet_id) {
            Some(p) => Ok(GetPetByIdResponse::Status200(p.clone())),
            None => Ok(GetPetByIdResponse::Status404),
        }
    }

    fn replace_pet(
        &self,
        path: Path<ReplacePetPathParams>,
        body: Json<NewPet>,
    ) -> Result<ReplacePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let id = path.0.pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(ReplacePetResponse::Status200(pet))
    }

    fn delete_pet(
        &self,
        path: Path<DeletePetPathParams>,
        _query: Query<DeletePetQueryParams>,
    ) -> Result<DeletePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.pets.remove(&path.0.pet_id);
        Ok(DeletePetResponse::Status204)
    }

    fn update_pet_status(
        &self,
        path: Path<UpdatePetStatusPathParams>,
        headers: UpdatePetStatusHeaderParams,
        body: Json<PetStatusUpdate>,
    ) -> Result<UpdatePetStatusResponse, ServerError> {
        if headers.if_match.is_empty() {
            return Err(ServerError::bad_request("missing If-Match header"));
        }
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let Some(pet) = guard.pets.get_mut(&path.0.pet_id) else {
            return Err(ServerError::not_found("pet not found"));
        };
        pet.status = Some(body.0.status);
        Ok(UpdatePetStatusResponse::Status200(pet.clone()))
    }
}

impl StoreApi for PetstoreServer {
    fn get_inventory(&self) -> Result<GetInventoryResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut counts: BTreeMap<String, i32> = BTreeMap::new();
        for pet in guard.pets.values() {
            if let Some(st) = &pet.status {
                *counts.entry(st.to_string()).or_insert(0) += 1;
            }
        }
        Ok(GetInventoryResponse::Status200(counts))
    }

    fn place_order(&self, body: Json<Order>) -> Result<PlaceOrderResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_order_id += 1;
        let oid = guard.next_order_id;
        let mut order = body.0;
        if order.id.is_none() {
            order.id = Some(oid);
        }
        guard.orders.insert(oid, order.clone());
        Ok(PlaceOrderResponse::Status200(order))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let srv = Arc::new(PetstoreServer::default());
    let app = rt_cli_axum_petstore::router::new(srv);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    println!("PORT={port}");
    std::io::stdout().flush()?;
    rt_cli_axum_petstore::server::serve(listener, app)?;
    Ok(())
}
"#;

    let _ = fs::create_dir_all(srv_bin_dir.join("src"));
    let _ = fs::write(base_dir.join("Cargo.toml"), ws_toml);
    let _ = fs::write(srv_bin_dir.join("Cargo.toml"), srv_toml);
    let _ = fs::write(srv_bin_dir.join("src/main.rs"), srv_main);
    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));

    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let build = Command::new("cargo")
        .args(["build", "--workspace", "--offline"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .output();

    match build {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!(
                    "cargo build rust-cli + rust-axum failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to run cargo build: {e}"),
            };
        }
    }

    let srv_bin = abs_target.join("debug/rt_cli_axum_server_bin");
    let cli_bin = abs_target.join("debug/rt_petstore_cli");

    let mut srv_child = match Command::new(&srv_bin)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn rust-axum server: {e}"),
            };
        }
    };

    let stop_srv = |c: &mut std::process::Child| {
        let _ = c.kill();
        let _ = c.wait();
    };

    let port = srv_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(port) = port else {
        stop_srv(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "rust-axum server failed to report bound port".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = Command::new(&cli_bin)
            .args(args)
            .output()
            .map_err(|e| format!("failed to invoke rust-cli binary: {e}"))?;
        let code = out.status.code().unwrap_or(-1);
        Ok((
            code,
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help lists generated subcommands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (Rusty, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "cli-bearer-token",
            "--body-json",
            r#"{"name":"Rusty","photoUrls":["https://img.example.com/rusty.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1.get("id").and_then(|v| v.as_i64()) != Some(1)
            || p1.get("name").and_then(|v| v.as_str()) != Some("Rusty")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (Ferris, pending) with --api-key
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"Ferris","photoUrls":["https://img.example.com/ferris.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2.get("id").and_then(|v| v.as_i64()) != Some(2)
            || p2.get("name").and_then(|v| v.as_str()) != Some("Ferris")
        {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> returns 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<serde_json::Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON stdout: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> returns only Rusty
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<serde_json::Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON stdout: {e}"))?;
        if avail.len() != 1 || avail[0].get("name").and_then(|v| v.as_str()) != Some("Rusty") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> Rusty
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("get-pet-by-id non-JSON stdout: {e}"))?;
        if got.get("name").and_then(|v| v.as_str()) != Some("Rusty") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON stdout: {e}"))?;
        if patched.get("status").and_then(|v| v.as_str()) != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    stop_srv(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: standalone generated rust-cli binary (--help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated rust-axum server"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("rust-cli <-> rust-axum failed: {e}"),
        },
    }
}

/// 16th live runtime suite: compiles BOTH the generated `rust-mcp-server` standalone STDIO MCP
/// binary AND a generated `rust-axum` HTTP server offline, boots the live `rust-axum` server,
/// spawns the `rust-mcp-server` binary over stdio pipes, and runs `initialize` -> `ping` ->
/// `tools/list` -> `tools/call` full CRUD round-trip (including 404 error handling)!
fn run_rust_mcp_server_rust_axum_live(tmp_root: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-rust-mcp-server<->rust-axum".to_string();
    let target_label = "rust-mcp-server<->rust-axum".to_string();

    let base_dir = tmp_root.join("interop-rust-mcp-axum");
    let _ = fs::remove_dir_all(&base_dir);
    let _ = fs::create_dir_all(&base_dir);

    let axum_dir = base_dir.join("axum_petstore");
    let mcp_dir = base_dir.join("petstore_mcp");
    let srv_bin_dir = base_dir.join("server_bin");

    let axum_opts = GeneratorOptions {
        package_name: Some("rt_rsmcp_axum_petstore".to_string()),
        ..GeneratorOptions::default()
    };
    let mcp_opts = GeneratorOptions {
        package_name: Some("rt_petstore_mcp_server".to_string()),
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::RustAxum,
        &axum_opts,
        &axum_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::RustMcpServer,
            &mcp_opts,
            &mcp_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let ws_toml = r#"[workspace]
resolver = "2"
members = [
    "axum_petstore",
    "server_bin",
    "petstore_mcp",
]
"#;
    let srv_toml = r#"[package]
name = "rt_rsmcp_axum_server_bin"
version = "0.1.0"
edition = "2021"

[dependencies]
rt_rsmcp_axum_petstore = { path = "../axum_petstore" }
"#;
    let srv_main = r#"#![forbid(unsafe_code)]

use rt_rsmcp_axum_petstore::apis::pet_api::{
    CreatePetResponse, DeletePetPathParams, DeletePetQueryParams, DeletePetResponse,
    GetPetByIdPathParams, GetPetByIdResponse, ListPetsHeaderParams, ListPetsQueryParams,
    ListPetsResponse, PetApi, ReplacePetPathParams, ReplacePetResponse,
    UpdatePetStatusHeaderParams, UpdatePetStatusPathParams, UpdatePetStatusResponse,
};
use rt_rsmcp_axum_petstore::apis::store_api::{
    GetInventoryResponse, PlaceOrderResponse, StoreApi,
};
use rt_rsmcp_axum_petstore::models::{NewPet, Order, Pet, PetStatus, PetStatusUpdate};
use rt_rsmcp_axum_petstore::server::{Json, Path, Query, ServerError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct StoreState {
    next_pet_id: i64,
    next_order_id: i64,
    pets: BTreeMap<i64, Pet>,
    orders: BTreeMap<i64, Order>,
}

#[derive(Default)]
struct PetstoreServer {
    state: Mutex<StoreState>,
}

impl PetApi for PetstoreServer {
    fn list_pets(
        &self,
        query: Query<ListPetsQueryParams>,
        _headers: ListPetsHeaderParams,
    ) -> Result<ListPetsResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut out: Vec<Pet> = guard
            .pets
            .values()
            .filter(|pet| match &query.0.status {
                Some(statuses) if !statuses.is_empty() => pet
                    .status
                    .as_ref()
                    .is_some_and(|st| statuses.contains(st)),
                _ => true,
            })
            .cloned()
            .collect();
        if let Some(lim) = query.0.limit {
            if lim >= 0 {
                out.truncate(lim as usize);
            }
        }
        Ok(ListPetsResponse::Status200(out))
    }

    fn create_pet(&self, body: Json<NewPet>) -> Result<CreatePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_pet_id += 1;
        let id = guard.next_pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(CreatePetResponse::Status201(pet))
    }

    fn get_pet_by_id(
        &self,
        path: Path<GetPetByIdPathParams>,
    ) -> Result<GetPetByIdResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        match guard.pets.get(&path.0.pet_id) {
            Some(p) => Ok(GetPetByIdResponse::Status200(p.clone())),
            None => Ok(GetPetByIdResponse::Status404),
        }
    }

    fn replace_pet(
        &self,
        path: Path<ReplacePetPathParams>,
        body: Json<NewPet>,
    ) -> Result<ReplacePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let id = path.0.pet_id;
        let req = body.0;
        let mut pet = Pet::new(id, req.name, req.photo_urls.unwrap_or_default());
        pet.category = req.category;
        pet.tags = req.tags;
        pet.status = req.status.or(Some(PetStatus::Available));
        guard.pets.insert(id, pet.clone());
        Ok(ReplacePetResponse::Status200(pet))
    }

    fn delete_pet(
        &self,
        path: Path<DeletePetPathParams>,
        _query: Query<DeletePetQueryParams>,
    ) -> Result<DeletePetResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.pets.remove(&path.0.pet_id);
        Ok(DeletePetResponse::Status204)
    }

    fn update_pet_status(
        &self,
        path: Path<UpdatePetStatusPathParams>,
        headers: UpdatePetStatusHeaderParams,
        body: Json<PetStatusUpdate>,
    ) -> Result<UpdatePetStatusResponse, ServerError> {
        if headers.if_match.is_empty() {
            return Err(ServerError::bad_request("missing If-Match header"));
        }
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let Some(pet) = guard.pets.get_mut(&path.0.pet_id) else {
            return Err(ServerError::not_found("pet not found"));
        };
        pet.status = Some(body.0.status);
        Ok(UpdatePetStatusResponse::Status200(pet.clone()))
    }
}

impl StoreApi for PetstoreServer {
    fn get_inventory(&self) -> Result<GetInventoryResponse, ServerError> {
        let guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        let mut counts: BTreeMap<String, i32> = BTreeMap::new();
        for pet in guard.pets.values() {
            if let Some(st) = &pet.status {
                *counts.entry(st.to_string()).or_insert(0) += 1;
            }
        }
        Ok(GetInventoryResponse::Status200(counts))
    }

    fn place_order(&self, body: Json<Order>) -> Result<PlaceOrderResponse, ServerError> {
        let mut guard = self.state.lock().map_err(|_| ServerError::internal("lock"))?;
        guard.next_order_id += 1;
        let oid = guard.next_order_id;
        let mut order = body.0;
        if order.id.is_none() {
            order.id = Some(oid);
        }
        guard.orders.insert(oid, order.clone());
        Ok(PlaceOrderResponse::Status200(order))
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let srv = Arc::new(PetstoreServer::default());
    let app = rt_rsmcp_axum_petstore::router::new(srv);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    println!("PORT={port}");
    std::io::stdout().flush()?;
    rt_rsmcp_axum_petstore::server::serve(listener, app)?;
    Ok(())
}
"#;

    let _ = fs::create_dir_all(srv_bin_dir.join("src"));
    let _ = fs::write(base_dir.join("Cargo.toml"), ws_toml);
    let _ = fs::write(srv_bin_dir.join("Cargo.toml"), srv_toml);
    let _ = fs::write(srv_bin_dir.join("src/main.rs"), srv_main);
    let _ = fs::copy("Cargo.lock", base_dir.join("Cargo.lock"));

    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let build = Command::new("cargo")
        .args(["build", "--workspace", "--offline"])
        .current_dir(&base_dir)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .output();

    match build {
        Ok(o) if o.status.success() => {}
        Ok(o) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!(
                    "cargo build rust-mcp-server + rust-axum failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ),
            };
        }
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to run cargo build: {e}"),
            };
        }
    }

    let srv_bin = abs_target.join("debug/rt_rsmcp_axum_server_bin");
    let mcp_bin = abs_target.join("debug/rt_petstore_mcp_server");

    let mut srv_child = match Command::new(&srv_bin)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn rust-axum server: {e}"),
            };
        }
    };

    let stop_child = |c: &mut std::process::Child| {
        let _ = c.kill();
        let _ = c.wait();
    };

    let port = srv_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(port) = port else {
        stop_child(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "rust-axum server failed to report bound port".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    // Spawn the generated `rust-mcp-server` binary over STDIO pipes
    let mut mcp_child = match Command::new(&mcp_bin)
        .args([
            "--base-url",
            &base_url,
            "--bearer-token",
            "rust-mcp-live-token",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            stop_child(&mut srv_child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn rust-mcp-server binary: {e}"),
            };
        }
    };

    let res: Result<usize, String> = (|| {
        let mut mcp_in = mcp_child
            .stdin
            .take()
            .ok_or_else(|| "missing mcp stdin pipe".to_string())?;
        let mcp_out = mcp_child
            .stdout
            .take()
            .ok_or_else(|| "missing mcp stdout pipe".to_string())?;
        let mut reader = BufReader::new(mcp_out);

        let mut rpc = |req: &Value| -> Result<Value, String> {
            let line = serde_json::to_string(req).map_err(|e| e.to_string())?;
            writeln!(mcp_in, "{line}").map_err(|e| format!("write mcp stdin: {e}"))?;
            mcp_in
                .flush()
                .map_err(|e| format!("flush mcp stdin: {e}"))?;
            if req.get("id").is_none() {
                return Ok(Value::Null);
            }
            let mut reply = String::new();
            let n = reader
                .read_line(&mut reply)
                .map_err(|e| format!("read mcp stdout: {e}"))?;
            if n == 0 {
                return Err("rust-mcp-server closed stdout unexpectedly".to_string());
            }
            serde_json::from_str(&reply)
                .map_err(|e| format!("invalid JSON-RPC response `{reply}`: {e}"))
        };

        // 1. initialize
        let init = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "parity-harness", "version": "1.0" } }
        }))?;
        if init["result"]["protocolVersion"].as_str() != Some("2024-11-05")
            || init["result"]["serverInfo"]["name"].as_str() != Some("rt_petstore_mcp_server")
        {
            return Err(format!("unexpected initialize response: {init}"));
        }

        // Send notifications/initialized (no id -> must emit NO response!)
        let _ = rpc(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;

        // 2. ping (verifies notification produced no spurious response)
        let ping = rpc(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))?;
        if ping["id"].as_i64() != Some(2) || !ping["result"].is_object() {
            return Err(format!("unexpected ping response: {ping}"));
        }

        // 3. tools/list (verifies all 8 tools + resolved inputSchema)
        let list = rpc(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }))?;
        let tools = list["result"]["tools"]
            .as_array()
            .ok_or_else(|| format!("missing tools array in {list}"))?;
        if tools.len() != 8 {
            return Err(format!(
                "expected 8 Petstore MCP tools, got {}",
                tools.len()
            ));
        }
        let create_tool = tools
            .iter()
            .find(|t| t["name"].as_str() == Some("createPet"))
            .ok_or_else(|| "createPet tool missing from tools/list".to_string())?;
        if create_tool["inputSchema"]["properties"]["newPet"]["properties"]["name"]["type"].as_str()
            != Some("string")
        {
            return Err(format!(
                "createPet inputSchema did not resolve NewPet $ref: {}",
                create_tool["inputSchema"]
            ));
        }

        // 4. tools/call: createPet #1 (McpRusty, available)
        let c1 = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "createPet",
                "arguments": {
                    "newPet": {
                        "name": "McpRusty",
                        "photoUrls": ["https://img.example.com/rusty.png"],
                        "status": "available"
                    }
                }
            }
        }))?;
        if c1["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("createPet #1 failed: {c1}"));
        }
        let p1: Value = serde_json::from_str(
            c1["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("parse createPet #1 text: {e}"))?;
        if p1["id"].as_i64() != Some(1) || p1["name"].as_str() != Some("McpRusty") {
            return Err(format!("unexpected createPet #1 body: {p1}"));
        }

        // 5. tools/call: createPet #2 (McpFerris, pending)
        let c2 = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "createPet",
                "arguments": {
                    "newPet": {
                        "name": "McpFerris",
                        "photoUrls": ["https://img.example.com/ferris.png"],
                        "status": "pending"
                    }
                }
            }
        }))?;
        if c2["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("createPet #2 failed: {c2}"));
        }
        let p2: Value = serde_json::from_str(
            c2["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("parse createPet #2 text: {e}"))?;
        if p2["id"].as_i64() != Some(2) {
            return Err(format!("unexpected createPet #2 body: {p2}"));
        }

        // 6. tools/call: listPets (filtered by status=['available'])
        let lp = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "listPets",
                "arguments": { "limit": 10, "status": ["available"] }
            }
        }))?;
        if lp["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("listPets failed: {lp}"));
        }
        let avail: Vec<Value> = serde_json::from_str(
            lp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("parse listPets text: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("McpRusty") {
            return Err(format!("unexpected listPets filtered result: {avail:?}"));
        }

        // 7. tools/call: getPetById (petId=1)
        let gp = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "getPetById", "arguments": { "petId": 1 } }
        }))?;
        if gp["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("getPetById(1) failed: {gp}"));
        }
        let got: Value = serde_json::from_str(
            gp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("parse getPetById text: {e}"))?;
        if got["name"].as_str() != Some("McpRusty") {
            return Err(format!("unexpected getPetById(1): {got}"));
        }

        // 8. tools/call: updatePetStatus (PATCH /pets/1 with If-Match)
        let up = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "updatePetStatus",
                "arguments": {
                    "petId": 1,
                    "ifMatch": "\"etag-rsmcp-1\"",
                    "petStatusUpdate": { "status": "sold", "reason": "adopted via Rust MCP" }
                }
            }
        }))?;
        if up["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("updatePetStatus failed: {up}"));
        }
        let patched: Value = serde_json::from_str(
            up["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("parse updatePetStatus text: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("unexpected updatePetStatus body: {patched}"));
        }

        // 9. tools/call: deletePet (DELETE /pets/2?hard=true -> 204)
        let dp = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "deletePet", "arguments": { "petId": 2, "hard": true } }
        }))?;
        if dp["result"]["isError"].as_bool() != Some(false) {
            return Err(format!("deletePet(2) failed: {dp}"));
        }

        // 10. tools/call: getPetById(2) -> HTTP 404 surfaces as MCP isError=true
        let nf = rpc(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "getPetById", "arguments": { "petId": 2 } }
        }))?;
        let nf_text = nf["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default();
        if nf["result"]["isError"].as_bool() != Some(true) || !nf_text.contains("404") {
            return Err(format!(
                "expected MCP isError=true with 404 on deleted pet #2, got {nf}"
            ));
        }

        drop(mcp_in);
        let status = mcp_child
            .wait()
            .map_err(|e| format!("wait rust-mcp-server: {e}"))?;
        if !status.success() {
            return Err(format!("rust-mcp-server exited non-zero: {status}"));
        }

        Ok(10)
    })();

    stop_child(&mut mcp_child);
    stop_child(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live STDIO JSON-RPC 2.0 -> HTTP checks verified: standalone generated rust-mcp-server binary (initialize, notifications/initialized, ping, tools/list with resolved inputSchema, tools/call createPet x2, filtered listPets, getPetById, updatePetStatus, deletePet, 404 isError) <-> live generated rust-axum server"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("rust-mcp-server <-> rust-axum failed: {e}"),
        },
    }
}

/// 17th live runtime suite: compiles BOTH the generated `go-cli` standalone binary AND a
/// generated `go-server` (Go 1.22+ `net/http`) binary offline, boots the live `go-server`,
/// and invokes the compiled `go-cli` binary as a real subprocess (`--help`, `create-pet` x2,
/// `list-pets`, filtered `list-pets`, `get-pet-by-id`, `update-pet-status`, `delete-pet`, and
/// `404` non-zero exit code)!
fn run_go_cli_go_server_live(
    tmp_root: &Path,
    local_go: bool,
    docker_go_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-go-cli<->go-server".to_string();
    let target_label = "go-cli<->go-server".to_string();

    if !local_go && docker_go_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `go` nor Docker golang image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-go-cli-server");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to create working directory: {e}"),
        };
    }
    let abs_base_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(&base_dir))
            .unwrap_or_else(|_| base_dir.clone())
    });

    let go_srv_pkg_dir = abs_base_dir.join("server/petserver");
    let go_cli_dir = abs_base_dir.join("cli");

    let mut srv_props = BTreeMap::new();
    srv_props.insert(
        "moduleName".to_string(),
        "example.com/gocliinterop/petserver".to_string(),
    );
    let srv_opts = GeneratorOptions {
        package_name: Some("petserver".to_string()),
        additional_properties: srv_props,
        ..GeneratorOptions::default()
    };

    let mut cli_props = BTreeMap::new();
    cli_props.insert(
        "moduleName".to_string(),
        "example.com/gocliinterop/petcli".to_string(),
    );
    let cli_opts = GeneratorOptions {
        package_name: Some("petcli".to_string()),
        additional_properties: cli_props,
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::GoServer,
        &srv_opts,
        &go_srv_pkg_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::GoCli,
            &cli_opts,
            &go_cli_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let srv_mod = r#"module example.com/gocliinterop/cmd

go 1.22

require example.com/gocliinterop/petserver v0.0.0

replace example.com/gocliinterop/petserver => ./petserver
"#;
    let srv_main = r#"package main

import (
	"context"
	"fmt"
	"net"
	"net/http"
	"os"
	"sort"
	"sync"

	"example.com/gocliinterop/petserver"
)

type petstoreImpl struct {
	mu          sync.Mutex
	nextPetID   int64
	nextOrderID int64
	pets        map[int64]petserver.Pet
	orders      map[int64]petserver.Order
}

func newPetstoreImpl() *petstoreImpl {
	return &petstoreImpl{
		pets:   make(map[int64]petserver.Pet),
		orders: make(map[int64]petserver.Order),
	}
}

func (s *petstoreImpl) ListPets(_ context.Context, params petserver.ListPetsParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	ids := make([]int64, 0, len(s.pets))
	for id := range s.pets {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })

	out := make([]petserver.Pet, 0, len(ids))
	for _, id := range ids {
		p := s.pets[id]
		if len(params.Status) > 0 {
			matched := false
			for _, want := range params.Status {
				if p.Status != nil && *p.Status == want {
					matched = true
					break
				}
			}
			if !matched {
				continue
			}
		}
		out = append(out, p)
	}
	if params.Limit != nil && int(*params.Limit) < len(out) {
		out = out[:int(*params.Limit)]
	}
	return petserver.ListPets200Response(out), nil
}

func (s *petstoreImpl) CreatePet(_ context.Context, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.nextPetID++
	id := s.nextPetID
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	photos := body.PhotoUrls
	if photos == nil {
		photos = []string{}
	}
	pet := petserver.Pet{
		Id:        id,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: photos,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[id] = pet
	return petserver.CreatePet201Response(pet), nil
}

func (s *petstoreImpl) GetPetById(_ context.Context, params petserver.GetPetByIdParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	return petserver.GetPetById200Response(pet), nil
}

func (s *petstoreImpl) ReplacePet(_ context.Context, params petserver.ReplacePetParams, body petserver.NewPet) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	st := petserver.PET_STATUS_AVAILABLE
	if body.Status != nil {
		st = *body.Status
	}
	pet := petserver.Pet{
		Id:        params.PetId,
		Name:      body.Name,
		Category:  body.Category,
		PhotoUrls: body.PhotoUrls,
		Tags:      body.Tags,
		Status:    &st,
	}
	s.pets[params.PetId] = pet
	return petserver.ReplacePet200Response(pet), nil
}

func (s *petstoreImpl) UpdatePetStatus(_ context.Context, params petserver.UpdatePetStatusParams, body petserver.PetStatusUpdate) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	pet, ok := s.pets[params.PetId]
	if !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	st := body.Status
	pet.Status = &st
	s.pets[params.PetId] = pet
	return petserver.UpdatePetStatus200Response(pet), nil
}

func (s *petstoreImpl) DeletePet(_ context.Context, params petserver.DeletePetParams) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.pets[params.PetId]; !ok {
		return petserver.ImplResponse{}, petserver.NotFoundError(fmt.Sprintf("pet %d not found", params.PetId))
	}
	delete(s.pets, params.PetId)
	return petserver.DeletePet204Response(), nil
}

func (s *petstoreImpl) GetInventory(_ context.Context) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	counts := make(map[string]int32)
	for _, p := range s.pets {
		if p.Status != nil {
			counts[string(*p.Status)]++
		}
	}
	return petserver.GetInventory200Response(counts), nil
}

func (s *petstoreImpl) PlaceOrder(_ context.Context, body petserver.Order) (petserver.ImplResponse, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.nextOrderID++
	id := s.nextOrderID
	body.Id = &id
	s.orders[id] = body
	return petserver.PlaceOrder200Response(body), nil
}

func main() {
	impl := newPetstoreImpl()
	mux := petserver.NewRouter(
		petserver.NewPetAPIController(impl),
		petserver.NewStoreAPIController(impl),
	)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		fmt.Fprintf(os.Stderr, "listen failed: %v\n", err)
		os.Exit(1)
	}
	port := ln.Addr().(*net.TCPAddr).Port
	fmt.Printf("PORT=%d\n", port)
	_ = os.Stdout.Sync()
	if err := http.Serve(ln, mux); err != nil {
		fmt.Fprintf(os.Stderr, "serve failed: %v\n", err)
		os.Exit(1)
	}
}
"#;

    let srv_root = abs_base_dir.join("server");
    if let Err(e) = fs::write(srv_root.join("go.mod"), srv_mod)
        .and_then(|_| fs::write(srv_root.join("main.go"), srv_main))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write Go server harness: {e}"),
        };
    }

    let srv_bin_name = if cfg!(windows) {
        "go_srv_bin.exe"
    } else {
        "go_srv_bin"
    };
    let cli_bin_name = if cfg!(windows) {
        "go_cli_bin.exe"
    } else {
        "go_cli_bin"
    };
    let srv_bin_path = abs_base_dir.join(srv_bin_name);
    let cli_bin_path = abs_base_dir.join(cli_bin_name);

    let format_cmd_err = |out: &std::process::Output| -> String {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.is_empty() {
            stderr
        } else {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };

    let build_res: Result<(), String> = if local_go {
        (|| {
            let b1 = Command::new("go")
                .args(["build", "-o"])
                .arg(&srv_bin_path)
                .arg(".")
                .current_dir(&srv_root)
                .env("CGO_ENABLED", "0")
                .output()
                .map_err(|e| format!("go build server: {e}"))?;
            if !b1.status.success() {
                return Err(format!(
                    "go-server build failed (exit {:?}): {}",
                    b1.status.code(),
                    format_cmd_err(&b1)
                ));
            }
            let b2 = Command::new("go")
                .args(["build", "-o"])
                .arg(&cli_bin_path)
                .arg("./cmd/petcli")
                .current_dir(&go_cli_dir)
                .env("CGO_ENABLED", "0")
                .output()
                .map_err(|e| format!("go build cli: {e}"))?;
            if b2.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "go-cli build failed (exit {:?}): {}",
                    b2.status.code(),
                    format_cmd_err(&b2)
                ))
            }
        })()
    } else {
        let img = docker_go_img.unwrap_or("golang:1.26-bookworm");
        let uid_gid = crate::current_uid_gid();
        let build_script = format!(
            "set -e; (cd /work/server && go build -o /work/{srv_bin_name} .); (cd /work/cli && go vet ./... && go build -o /work/{cli_bin_name} ./cmd/petcli)"
        );
        Command::new("docker")
            .args([
                "run",
                "--rm",
                "--network",
                "none",
                "--user",
                &uid_gid,
                "-e",
                "CGO_ENABLED=0",
                "-e",
                "GOCACHE=/tmp/go-build",
                "-e",
                "GOPATH=/tmp/go",
                "-v",
                &format!("{}:/work", abs_base_dir.display()),
                img,
                "sh",
                "-c",
                &build_script,
            ])
            .output()
            .map_err(|e| format!("docker go build failed: {e}"))
            .and_then(|o| {
                if o.status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "docker go build failed (exit {:?}): {}",
                        o.status.code(),
                        format_cmd_err(&o)
                    ))
                }
            })
    };

    if let Err(e) = build_res {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    if !srv_bin_path.is_file() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!(
                "go-server binary missing after build: {}",
                srv_bin_path.display()
            ),
        };
    }
    if !cli_bin_path.is_file() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!(
                "go-cli binary missing after build: {}",
                cli_bin_path.display()
            ),
        };
    }

    let mut srv_child = match Command::new(&srv_bin_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!(
                    "failed to spawn go-server binary ({}): {e}",
                    srv_bin_path.display()
                ),
            };
        }
    };

    let stop_srv = |c: &mut std::process::Child| {
        let _ = c.kill();
        let _ = c.wait();
    };

    let port = srv_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(port) = port else {
        stop_srv(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "go-server did not report bound PORT".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = Command::new(&cli_bin_path)
            .args(args)
            .output()
            .map_err(|e| {
                format!(
                    "failed to invoke go-cli binary ({}): {e}",
                    cli_bin_path.display()
                )
            })?;
        let code = out.status.code().unwrap_or(-1);
        Ok((
            code,
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help lists generated subcommands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (GoGopher, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "go-cli-bearer-token",
            "--body-json",
            r#"{"name":"GoGopher","photoUrls":["https://img.example.com/gopher.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1["id"].as_i64() != Some(1)
            || p1["name"].as_str() != Some("GoGopher")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (GoMarmot, pending) with --api-key (global flags before subcommand)
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "go-cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"GoMarmot","photoUrls":["https://img.example.com/marmot.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2["id"].as_i64() != Some(2) || p2["name"].as_str() != Some("GoMarmot") {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> 1 pet (GoGopher)
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("GoGopher") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> GoGopher
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: Value =
            serde_json::from_str(&stdout).map_err(|e| format!("get-pet-by-id non-JSON: {e}"))?;
        if got["name"].as_str() != Some("GoGopher") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-go-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-go-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted via Go CLI"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    stop_srv(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: standalone generated go-cli binary (--help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated go-server (Go 1.22+ net/http)"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("go-cli <-> go-server failed: {e}"),
        },
    }
}

/// Suite 18: Generated `typescript-node-cli` (zero-dep strict TypeScript / Node CLI using built-in
/// `fetch`) <-> live generated `typescript-node-server` (zero-dep Node `node:http` server).
fn run_ts_node_cli_ts_node_server_live(tmp_root: &Path, tsc: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-ts-node-cli<->ts-node-server".to_string();
    let target_label = "typescript-node-cli<->typescript-node-server".to_string();

    let base_dir = tmp_root.join("interop-ts-node-cli-server");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to create working directory: {e}"),
        };
    }
    let abs_base_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(&base_dir))
            .unwrap_or_else(|_| base_dir.clone())
    });

    let ts_srv_src = abs_base_dir.join("ts-server-src");
    let ts_srv_dist = abs_base_dir.join("ts-server-dist");
    let ts_cli_src = abs_base_dir.join("ts-cli-src");
    let ts_cli_dist = abs_base_dir.join("ts-cli-dist");

    let default_opts = GeneratorOptions::default();
    let cli_opts = GeneratorOptions {
        package_name: Some("petcli".to_string()),
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::TypescriptNodeServer,
        &default_opts,
        &ts_srv_src,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::TypescriptNodeCli,
            &cli_opts,
            &ts_cli_src,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let ambient_dts = r#"declare module 'node:http' {
    export interface IncomingHttpHeaders {
        [header: string]: string | string[] | undefined;
    }
    export interface IncomingMessage {
        method?: string;
        url?: string;
        headers: IncomingHttpHeaders;
        on(event: 'data', listener: (chunk: Uint8Array | string) => void): this;
        on(event: 'end', listener: () => void): this;
        on(event: 'error', listener: (err: Error) => void): this;
        on(event: string, listener: (...args: any[]) => void): this;
    }
    export interface ServerResponse {
        writeHead(statusCode: number, headers?: Record<string, string | string[] | number>): this;
        end(chunk?: Uint8Array | string, cb?: () => void): this;
    }
    export interface AddressInfo {
        address: string;
        family: string;
        port: number;
    }
    export interface Server {
        listen(port?: number, hostname?: string, listeningListener?: () => void): this;
        address(): AddressInfo | string | null;
        close(callback?: (err?: Error) => void): this;
    }
    export function createServer(
        requestListener?: (req: IncomingMessage, res: ServerResponse) => void,
    ): Server;
}
"#;

    let ts_main = r#"import {
    createServer,
    created,
    noContent,
    ok,
    HttpError,
    PetStatus,
    type CreatePetRequest,
    type DeletePetRequest,
    type GetPetByIdRequest,
    type ListPetsRequest,
    type Order,
    type Pet,
    type PetApiHandler,
    type PlaceOrderRequest,
    type ReplacePetRequest,
    type StoreApiHandler,
    type UpdatePetStatusRequest,
} from './index';

class InMemoryPetstore implements PetApiHandler, StoreApiHandler {
    private nextPetId = 0;
    private nextOrderId = 0;
    private readonly pets = new Map<number, Pet>();
    private readonly orders = new Map<number, Order>();

    listPets(request: ListPetsRequest) {
        const ids = Array.from(this.pets.keys()).sort((a, b) => a - b);
        let out: Pet[] = [];
        for (const id of ids) {
            const p = this.pets.get(id);
            if (!p) continue;
            if (request.status && request.status.length > 0) {
                if (!p.status || !request.status.includes(p.status)) {
                    continue;
                }
            }
            out.push(p);
        }
        if (request.limit !== undefined && request.limit < out.length) {
            out = out.slice(0, Math.max(0, request.limit));
        }
        return ok(out);
    }

    createPet(request: CreatePetRequest) {
        const id = ++this.nextPetId;
        const np = request.newPet;
        const pet: Pet = {
            id,
            name: np.name,
            category: np.category,
            photoUrls: np.photoUrls ?? [],
            tags: np.tags,
            status: np.status ?? PetStatus.Available,
        };
        this.pets.set(id, pet);
        return created(pet);
    }

    getPetById(request: GetPetByIdRequest) {
        const pet = this.pets.get(request.petId);
        if (!pet) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        return ok(pet);
    }

    replacePet(request: ReplacePetRequest) {
        if (!this.pets.has(request.petId)) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        const np = request.newPet;
        const pet: Pet = {
            id: request.petId,
            name: np.name,
            category: np.category,
            photoUrls: np.photoUrls ?? [],
            tags: np.tags,
            status: np.status ?? PetStatus.Available,
        };
        this.pets.set(request.petId, pet);
        return ok(pet);
    }

    updatePetStatus(request: UpdatePetStatusRequest) {
        const existing = this.pets.get(request.petId);
        if (!existing) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        const updated: Pet = {
            ...existing,
            status: request.petStatusUpdate.status,
        };
        this.pets.set(request.petId, updated);
        return ok(updated);
    }

    deletePet(request: DeletePetRequest) {
        if (!this.pets.delete(request.petId)) {
            throw HttpError.notFound(`pet ${request.petId} not found`);
        }
        return noContent();
    }

    getInventory() {
        const counts: { [key: string]: number } = {};
        for (const p of this.pets.values()) {
            if (p.status) {
                counts[p.status] = (counts[p.status] || 0) + 1;
            }
        }
        return ok(counts);
    }

    placeOrder(request: PlaceOrderRequest) {
        const o = request.order;
        const id = o.id && o.id !== 0 ? o.id : ++this.nextOrderId;
        const saved: Order = {
            ...o,
            id,
            complete: o.complete ?? true,
        };
        this.orders.set(id, saved);
        return ok(saved);
    }
}

const impl = new InMemoryPetstore();
const server = createServer({ petApi: impl, storeApi: impl }, { basePath: '' });
server.listen(0, '127.0.0.1', () => {
    const addr = server.address();
    if (addr && typeof addr === 'object') {
        console.log(`PORT=${addr.port}`);
    }
});
"#;

    if let Err(e) = fs::write(ts_srv_src.join("__ambient_node_http.d.ts"), ambient_dts)
        .and_then(|_| fs::write(ts_srv_src.join("main.ts"), ts_main))
        .map_err(|e| e.to_string())
        .and_then(|_| compile_ts_to_cjs(&ts_srv_src, &ts_srv_dist, tsc))
        .and_then(|_| compile_ts_to_cjs(&ts_cli_src, &ts_cli_dist, tsc))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("TypeScript compile failed: {e}"),
        };
    }

    let srv_entry = fs::canonicalize(ts_srv_dist.join("main.js"))
        .unwrap_or_else(|_| ts_srv_dist.join("main.js"));
    let cli_entry =
        fs::canonicalize(ts_cli_dist.join("cli.js")).unwrap_or_else(|_| ts_cli_dist.join("cli.js"));

    if !srv_entry.is_file() || !cli_entry.is_file() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!(
                "compiled JS entry missing: server={} cli={}",
                srv_entry.display(),
                cli_entry.display()
            ),
        };
    }

    let mut srv_child = match Command::new("node")
        .arg(&srv_entry)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn typescript-node-server: {e}"),
            };
        }
    };

    let stop_srv = |c: &mut std::process::Child| {
        let _ = c.kill();
        let _ = c.wait();
    };

    let port = srv_child.stdout.take().and_then(|stdout| {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        line.trim()
            .strip_prefix("PORT=")
            .and_then(|p| p.parse::<u16>().ok())
    });
    let Some(port) = port else {
        stop_srv(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "typescript-node-server did not emit PORT=<n> on startup".to_string(),
        };
    };
    let base_url = format!("http://127.0.0.1:{port}");

    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = Command::new("node")
            .arg(&cli_entry)
            .args(args)
            .output()
            .map_err(|e| {
                format!(
                    "failed to invoke typescript-node-cli ({}): {e}",
                    cli_entry.display()
                )
            })?;
        let code = out.status.code().unwrap_or(-1);
        Ok((
            code,
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help and list-commands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (NodeNova, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "ts-cli-bearer-token",
            "--body-json",
            r#"{"name":"NodeNova","photoUrls":["https://img.example.com/nova.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1["id"].as_i64() != Some(1)
            || p1["name"].as_str() != Some("NodeNova")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (TsComet, pending) with --api-key (global flags before subcommand)
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "ts-cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"TsComet","photoUrls":["https://img.example.com/comet.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2["id"].as_i64() != Some(2) || p2["name"].as_str() != Some("TsComet") {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> 1 pet (NodeNova)
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("NodeNova") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> NodeNova
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: Value =
            serde_json::from_str(&stdout).map_err(|e| format!("get-pet-by-id non-JSON: {e}"))?;
        if got["name"].as_str() != Some("NodeNova") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-ts-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-ts-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted via TS CLI"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    stop_srv(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: generated typescript-node-cli via Node fetch (--help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated typescript-node-server (node:http)"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("typescript-node-cli <-> typescript-node-server failed: {e}"),
        },
    }
}

/// Suite 19: Generated `php-cli` (zero-dep PHP 8.3 strict CLI using `stream_context_create` /
/// `file_get_contents`) <-> live generated `php-server` (`php -S`).
fn run_php_cli_php_server_live(
    tmp_root: &Path,
    local_php: bool,
    docker_php_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-php-cli<->php-server".to_string();
    let target_label = "php-cli<->php-server".to_string();

    if !local_php && docker_php_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `php` nor Docker PHP 8.3 image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-php-cli-server");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to create working directory: {e}"),
        };
    }
    let abs_base_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(&base_dir))
            .unwrap_or_else(|_| base_dir.clone())
    });

    let php_srv_dir = abs_base_dir.join("php-server");
    let php_cli_dir = abs_base_dir.join("php-cli");
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::PhpServer,
        &default_opts,
        &php_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::PhpCli,
            &default_opts,
            &php_cli_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let php_entry = r#"<?php
declare(strict_types=1);

require_once __DIR__ . '/lib/autoload.php';

use OpenAPI\Server\Api\PetApiController;
use OpenAPI\Server\Api\PetApiHandlerInterface;
use OpenAPI\Server\Api\StoreApiController;
use OpenAPI\Server\Api\StoreApiHandlerInterface;
use OpenAPI\Server\ApiServerException;
use OpenAPI\Server\Model\NewPet;
use OpenAPI\Server\Model\Order;
use OpenAPI\Server\Model\Pet;
use OpenAPI\Server\Model\PetStatus;
use OpenAPI\Server\Model\PetStatusUpdate;
use OpenAPI\Server\Router;
use OpenAPI\Server\ServerRequest;
use OpenAPI\Server\ServerResponse;

final class FileBackedPetstoreCli implements PetApiHandlerInterface, StoreApiHandlerInterface
{
    public function __construct(private readonly string $stateFile) {}

    /** @return array{nextPetId: int, nextOrderId: int, pets: array<string, array<string, mixed>>, orders: array<string, array<string, mixed>>} */
    private function loadState(): array
    {
        if (!is_file($this->stateFile)) {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        $raw = file_get_contents($this->stateFile);
        if (!is_string($raw) || $raw === '') {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        $decoded = json_decode($raw, true);
        if (!is_array($decoded)) {
            return ['nextPetId' => 0, 'nextOrderId' => 0, 'pets' => [], 'orders' => []];
        }
        return [
            'nextPetId' => (int) ($decoded['nextPetId'] ?? 0),
            'nextOrderId' => (int) ($decoded['nextOrderId'] ?? 0),
            'pets' => is_array($decoded['pets'] ?? null) ? $decoded['pets'] : [],
            'orders' => is_array($decoded['orders'] ?? null) ? $decoded['orders'] : [],
        ];
    }

    /** @param array{nextPetId: int, nextOrderId: int, pets: array<string, array<string, mixed>>, orders: array<string, array<string, mixed>>} $state */
    private function saveState(array $state): void
    {
        file_put_contents($this->stateFile, json_encode($state), LOCK_EX);
    }

    public function listPets(?int $limit, ?array $status, ?string $x_request_id, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        ksort($state['pets'], SORT_NUMERIC);
        $allowed = null;
        if ($status !== null && $status !== []) {
            $allowed = array_map(
                static fn (mixed $s): string => $s instanceof PetStatus ? $s->value : (string) $s,
                $status,
            );
        }
        $out = [];
        foreach ($state['pets'] as $row) {
            $pet = Pet::fromArray($row);
            if ($allowed !== null) {
                $st = $pet->status?->value;
                if ($st === null || !in_array($st, $allowed, true)) {
                    continue;
                }
            }
            $out[] = $pet;
        }
        if ($limit !== null && $limit < count($out)) {
            $out = array_slice($out, 0, max(0, $limit));
        }
        return ServerResponse::ok($out);
    }

    public function createPet(NewPet $new_pet, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $id = ++$state['nextPetId'];
        $pet = new Pet(
            id: $id,
            name: $new_pet->name,
            photo_urls: $new_pet->photo_urls ?? [],
            category: $new_pet->category,
            tags: $new_pet->tags,
            status: $new_pet->status ?? PetStatus::AVAILABLE,
        );
        $state['pets'][(string) $id] = $pet->toArray();
        $this->saveState($state);
        return ServerResponse::created($pet);
    }

    public function getPetById(int $pet_id, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        return ServerResponse::ok(Pet::fromArray($state['pets'][$key]));
    }

    public function replacePet(int $pet_id, NewPet $new_pet, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        $pet = new Pet(
            id: $pet_id,
            name: $new_pet->name,
            photo_urls: $new_pet->photo_urls ?? [],
            category: $new_pet->category,
            tags: $new_pet->tags,
            status: $new_pet->status ?? PetStatus::AVAILABLE,
        );
        $state['pets'][$key] = $pet->toArray();
        $this->saveState($state);
        return ServerResponse::ok($pet);
    }

    public function updatePetStatus(int $pet_id, string $if_match, PetStatusUpdate $pet_status_update, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        $existing = Pet::fromArray($state['pets'][$key]);
        $updated = new Pet(
            id: $existing->id,
            name: $existing->name,
            photo_urls: $existing->photo_urls,
            category: $existing->category,
            tags: $existing->tags,
            status: $pet_status_update->status,
            birth_date: $existing->birth_date,
            weight_kg: $existing->weight_kg,
        );
        $state['pets'][$key] = $updated->toArray();
        $this->saveState($state);
        return ServerResponse::ok($updated);
    }

    public function deletePet(int $pet_id, ?bool $hard, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $key = (string) $pet_id;
        if (!isset($state['pets'][$key])) {
            throw ApiServerException::notFound("pet {$pet_id} not found");
        }
        unset($state['pets'][$key]);
        $this->saveState($state);
        return ServerResponse::noContent();
    }

    public function getInventory(ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $counts = [];
        foreach ($state['pets'] as $row) {
            $pet = Pet::fromArray($row);
            if ($pet->status !== null) {
                $k = $pet->status->value;
                $counts[$k] = ($counts[$k] ?? 0) + 1;
            }
        }
        return ServerResponse::ok($counts);
    }

    public function placeOrder(Order $order, ServerRequest $request): ServerResponse
    {
        $state = $this->loadState();
        $id = ($order->id !== null && $order->id !== 0) ? $order->id : ++$state['nextOrderId'];
        $saved = new Order(
            pet_id: $order->pet_id,
            quantity: $order->quantity,
            id: $id,
            ship_date: $order->ship_date,
            status: $order->status,
            complete: $order->complete ?? true,
        );
        $state['orders'][(string) $id] = $saved->toArray();
        $this->saveState($state);
        return ServerResponse::ok($saved);
    }
}

$stateFile = getenv('PETSTORE_STATE_FILE');
if (!is_string($stateFile) || $stateFile === '') {
    $stateFile = sys_get_temp_dir() . '/oapi_php_cli_srv_state.json';
}

$impl = new FileBackedPetstoreCli($stateFile);
$router = new Router(basePath: '');
(new PetApiController($impl))->register($router);
(new StoreApiController($impl))->register($router);
$router->handleGlobals();
"#;

    let entry_path = php_srv_dir.join("server_entry.php");
    if let Err(e) = fs::write(&entry_path, php_entry) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write PHP server entry script: {e}"),
        };
    }

    let abs_entry_path = fs::canonicalize(&entry_path).unwrap_or_else(|_| entry_path.clone());
    let abs_cli_entry = fs::canonicalize(php_cli_dir.join("cli.php"))
        .unwrap_or_else(|_| php_cli_dir.join("cli.php"));
    let abs_srv_dir = fs::canonicalize(&php_srv_dir).unwrap_or_else(|_| php_srv_dir.clone());
    let abs_cli_dir = fs::canonicalize(&php_cli_dir).unwrap_or_else(|_| php_cli_dir.clone());

    if !abs_entry_path.is_file() || !abs_cli_entry.is_file() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!(
                "PHP entry script missing: server={} cli={}",
                abs_entry_path.display(),
                abs_cli_entry.display()
            ),
        };
    }

    let port = match TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()) {
        Ok(addr) => addr.port(),
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to pick ephemeral port: {e}"),
            };
        }
    };

    let state_file = format!(
        "/tmp/oapi_php_cli_srv_state_{}_{}.json",
        std::process::id(),
        port
    );
    let _ = fs::remove_file(&state_file);
    let docker_container_name = format!("oapi-php-cli-srv-{}-{}", std::process::id(), port);
    let bind_addr = format!("127.0.0.1:{port}");
    let docker_img = docker_php_img.unwrap_or("php:8.3-cli-alpine");

    let mut srv_child = if local_php {
        match Command::new("php")
            .args(["-S", &bind_addr])
            .arg(&abs_entry_path)
            .env("PETSTORE_STATE_FILE", &state_file)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!(
                        "failed to spawn local php -S server ({}): {e}",
                        abs_entry_path.display()
                    ),
                };
            }
        }
    } else {
        match Command::new("docker")
            .args([
                "run",
                "--rm",
                "--name",
                &docker_container_name,
                "--network",
                "host",
                "-e",
                &format!("PETSTORE_STATE_FILE={state_file}"),
                "-v",
                &format!("{}:/work:ro", abs_srv_dir.display()),
                docker_img,
                "php",
                "-S",
                &bind_addr,
                "/work/server_entry.php",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn docker php -S server: {e}"),
                };
            }
        }
    };

    let stop_srv = |child: &mut std::process::Child| {
        if !local_php {
            let _ = Command::new("docker")
                .args(["rm", "-f", &docker_container_name])
                .output();
        }
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(&state_file);
    };

    let mut ready = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(Some(status)) = srv_child.try_wait() {
            let mut err_buf = String::new();
            if let Some(mut se) = srv_child.stderr.take() {
                let _ = se.read_to_string(&mut err_buf);
            }
            stop_srv(&mut srv_child);
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("php -S exited early ({status}): {}", err_buf.trim()),
            };
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if !ready {
        stop_srv(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("php -S did not start listening on {bind_addr} within 10s"),
        };
    }

    let base_url = format!("http://127.0.0.1:{port}");

    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = if local_php {
            Command::new("php")
                .arg(&abs_cli_entry)
                .args(args)
                .output()
                .map_err(|e| {
                    format!(
                        "failed to invoke local php-cli ({}): {e}",
                        abs_cli_entry.display()
                    )
                })?
        } else {
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "-v",
                    &format!("{}:/cli:ro", abs_cli_dir.display()),
                    docker_img,
                    "php",
                    "/cli/cli.php",
                ])
                .args(args)
                .output()
                .map_err(|e| format!("failed to invoke docker php-cli: {e}"))?
        };
        let code = out.status.code().unwrap_or(-1);
        Ok((
            code,
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help lists generated subcommands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (ElePHPant, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "php-cli-bearer-token",
            "--body-json",
            r#"{"name":"ElePHPant","photoUrls":["https://img.example.com/elephpant.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1["id"].as_i64() != Some(1)
            || p1["name"].as_str() != Some("ElePHPant")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (PhpFalcon, pending) with --api-key (global flags before subcommand)
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "php-cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"PhpFalcon","photoUrls":["https://img.example.com/falcon.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2["id"].as_i64() != Some(2) || p2["name"].as_str() != Some("PhpFalcon") {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> 1 pet (ElePHPant)
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("ElePHPant") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> ElePHPant
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: Value =
            serde_json::from_str(&stdout).map_err(|e| format!("get-pet-by-id non-JSON: {e}"))?;
        if got["name"].as_str() != Some("ElePHPant") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-php-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-php-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted via PHP CLI"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    stop_srv(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: generated zero-dep php-cli (stream_context_create/file_get_contents; --help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated php-server (php -S)"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("php-cli <-> php-server failed: {e}"),
        },
    }
}

fn collect_files_with_ext_rt(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                collect_files_with_ext_rt(&p, ext, out);
            } else if p.extension().and_then(|s| s.to_str()) == Some(ext) {
                out.push(p);
            }
        }
    }
}

/// Suite 20: Generated `python-cli` (zero-dep Python 3.12+ `argparse` + `urllib.request` CLI) <->
/// live generated `python-stdlib-server` (`http.server.ThreadingHTTPServer`).
fn run_python_cli_python_stdlib_server_live(tmp_root: &Path) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-python-cli<->python-stdlib-server".to_string();
    let target_label = "python-cli<->python-stdlib-server".to_string();

    let base_dir = tmp_root.join("interop-python-cli-server");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to create working directory: {e}"),
        };
    }
    let abs_base_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(&base_dir))
            .unwrap_or_else(|_| base_dir.clone())
    });

    let py_srv_dir = abs_base_dir.join("py-server");
    let py_cli_dir = abs_base_dir.join("py-cli");
    let default_opts = GeneratorOptions::default();

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::PythonStdlibServer,
        &default_opts,
        &py_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::PythonCli,
            &default_opts,
            &py_cli_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let py_server_main = r#"from __future__ import annotations
import sys
import threading

sys.path.insert(0, sys.argv[1])

from openapi_server import (
    HttpError,
    NewPet,
    NotFoundError,
    Order,
    Pet,
    PetApiHandler,
    PetStatus,
    PetStatusUpdate,
    Response,
    StoreApiHandler,
    build_router,
    create_server,
)


class InMemoryPetstore(PetApiHandler, StoreApiHandler):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._next_pet_id = 0
        self._next_order_id = 0
        self._pets: dict[int, Pet] = {}
        self._orders: dict[int, Order] = {}

    def list_pets(self, limit=None, status=None, x_request_id=None):
        with self._lock:
            pets = [self._pets[k] for k in sorted(self._pets.keys())]
            if status:
                allowed = {s.value if hasattr(s, "value") else str(s) for s in status}
                pets = [
                    p
                    for p in pets
                    if p.status is not None
                    and (p.status.value if hasattr(p.status, "value") else str(p.status))
                    in allowed
                ]
            if limit is not None and limit >= 0:
                pets = pets[:limit]
            return pets

    def create_pet(self, new_pet: NewPet):
        with self._lock:
            self._next_pet_id += 1
            pid = self._next_pet_id
            pet = Pet(
                id=pid,
                name=new_pet.name,
                photo_urls=list(new_pet.photo_urls) if new_pet.photo_urls is not None else [],
                category=new_pet.category,
                tags=new_pet.tags,
                status=new_pet.status if new_pet.status is not None else PetStatus.AVAILABLE,
            )
            self._pets[pid] = pet
            return Response.json(pet, status=201)

    def get_pet_by_id(self, pet_id: int):
        with self._lock:
            pet = self._pets.get(pet_id)
            if pet is None:
                raise NotFoundError(f"pet {pet_id} not found")
            return pet

    def replace_pet(self, pet_id: int, new_pet: NewPet):
        with self._lock:
            if pet_id not in self._pets:
                raise NotFoundError(f"pet {pet_id} not found")
            pet = Pet(
                id=pet_id,
                name=new_pet.name,
                photo_urls=list(new_pet.photo_urls) if new_pet.photo_urls is not None else [],
                category=new_pet.category,
                tags=new_pet.tags,
                status=new_pet.status if new_pet.status is not None else PetStatus.AVAILABLE,
            )
            self._pets[pet_id] = pet
            return pet

    def update_pet_status(self, pet_id: int, if_match: str, pet_status_update: PetStatusUpdate):
        if not if_match:
            raise HttpError(400, "missing If-Match header", code="bad_request")
        with self._lock:
            pet = self._pets.get(pet_id)
            if pet is None:
                raise NotFoundError(f"pet {pet_id} not found")
            pet.status = pet_status_update.status
            return pet

    def delete_pet(self, pet_id: int, hard=None):
        with self._lock:
            if pet_id not in self._pets:
                raise NotFoundError(f"pet {pet_id} not found")
            del self._pets[pet_id]
            return Response.no_content()

    def get_inventory(self):
        with self._lock:
            counts: dict[str, int] = {}
            for p in self._pets.values():
                if p.status is not None:
                    key = p.status.value if hasattr(p.status, "value") else str(p.status)
                    counts[key] = counts.get(key, 0) + 1
            return counts

    def place_order(self, order: Order):
        with self._lock:
            self._next_order_id += 1
            oid = order.id if order.id else self._next_order_id
            saved = Order(
                id=oid,
                pet_id=order.pet_id,
                quantity=order.quantity,
                status=order.status,
                complete=order.complete if order.complete is not None else True,
                ship_date=order.ship_date,
            )
            self._orders[oid] = saved
            return saved


store = InMemoryPetstore()
router = build_router(pet=store, store=store)
server = create_server(router, host="127.0.0.1", port=0, quiet=True)
print(f"PORT={server.port}", flush=True)
try:
    server.serve_forever()
except KeyboardInterrupt:
    pass
finally:
    server.server_close()
"#;

    let srv_script = abs_base_dir.join("run_py_server.py");
    if let Err(e) = fs::write(&srv_script, py_server_main) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write run_py_server.py: {e}"),
        };
    }

    let abs_srv_script = fs::canonicalize(&srv_script).unwrap_or_else(|_| srv_script.clone());
    let abs_srv_dir = fs::canonicalize(&py_srv_dir).unwrap_or_else(|_| py_srv_dir.clone());
    let abs_cli_py =
        fs::canonicalize(py_cli_dir.join("cli.py")).unwrap_or_else(|_| py_cli_dir.join("cli.py"));

    let mut srv_child = match Command::new("python3")
        .arg(&abs_srv_script)
        .arg(&abs_srv_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            return RuntimeTestResult {
                suite,
                target: target_label,
                passed: false,
                requests_verified: 0,
                elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                detail: format!("failed to spawn python-stdlib-server: {e}"),
            };
        }
    };

    let mut bound_port: Option<u16> = None;
    if let Some(stdout) = srv_child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() {
            if let Some(p) = line.trim().strip_prefix("PORT=") {
                bound_port = p.parse::<u16>().ok();
            }
        }
    }
    let Some(port) = bound_port else {
        let _ = srv_child.kill();
        let _ = srv_child.wait();
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "python-stdlib-server did not emit PORT=<n>".to_string(),
        };
    };

    let base_url = format!("http://127.0.0.1:{port}");
    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = Command::new("python3")
            .arg(&abs_cli_py)
            .args(args)
            .output()
            .map_err(|e| {
                format!(
                    "failed to invoke python-cli ({}): {e}",
                    abs_cli_py.display()
                )
            })?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help lists generated subcommands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (PyCliOtter, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "py-cli-bearer-token",
            "--body-json",
            r#"{"name":"PyCliOtter","photoUrls":["https://img.example.com/otter.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1["id"].as_i64() != Some(1)
            || p1["name"].as_str() != Some("PyCliOtter")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (PyCliLynx, pending) with --api-key (global flags BEFORE subcommand)
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "py-cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"PyCliLynx","photoUrls":["https://img.example.com/lynx.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2["id"].as_i64() != Some(2) || p2["name"].as_str() != Some("PyCliLynx") {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> 1 pet (PyCliOtter)
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("PyCliOtter") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> PyCliOtter
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: Value =
            serde_json::from_str(&stdout).map_err(|e| format!("get-pet-by-id non-JSON: {e}"))?;
        if got["name"].as_str() != Some("PyCliOtter") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-py-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-py-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted via Python CLI"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    let _ = srv_child.kill();
    let _ = srv_child.wait();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: generated zero-dep python-cli (argparse + urllib.request; --help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated python-stdlib-server (ThreadingHTTPServer)"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("python-cli <-> python-stdlib-server failed: {e}"),
        },
    }
}

/// Suite 21: Generated `java-cli` (zero-dep JDK 21 `java.net.http.HttpClient` CLI) <->
/// live generated `java-server` (JDK 21 `com.sun.net.httpserver.HttpServer`).
fn run_java_cli_java_server_live(
    tmp_root: &Path,
    local_javac: bool,
    docker_java_img: Option<&str>,
) -> RuntimeTestResult {
    let t0 = Instant::now();
    let suite = "petstore-java-cli<->java-server".to_string();
    let target_label = "java-cli<->java-server".to_string();

    if !local_javac && docker_java_img.is_none() {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: 0.0,
            detail: "neither local `javac`/`java` nor Docker Java 21 image available".to_string(),
        };
    }

    let base_dir = tmp_root.join("interop-java-cli-server");
    let _ = fs::remove_dir_all(&base_dir);
    if let Err(e) = fs::create_dir_all(&base_dir) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to create working directory: {e}"),
        };
    }
    let abs_base_dir = fs::canonicalize(&base_dir).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|cwd| cwd.join(&base_dir))
            .unwrap_or_else(|_| base_dir.clone())
    });

    let java_srv_dir = abs_base_dir.join("java-server");
    let java_cli_dir = abs_base_dir.join("java-cli");

    let srv_opts = GeneratorOptions {
        package_name: Some("org.interop.javaclisrv".to_string()),
        ..GeneratorOptions::default()
    };
    let cli_opts = GeneratorOptions {
        package_name: Some("org.interop.javacli".to_string()),
        ..GeneratorOptions::default()
    };

    if let Err(e) = generate_fixture_sdk(
        "fixtures/01_petstore_crud.yaml",
        Target::JavaServer,
        &srv_opts,
        &java_srv_dir,
    )
    .and_then(|_| {
        generate_fixture_sdk(
            "fixtures/01_petstore_crud.yaml",
            Target::JavaCli,
            &cli_opts,
            &java_cli_dir,
        )
    }) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("codegen setup failed: {e}"),
        };
    }

    let java_srv_main = r#"package org.interop.javaclisrv;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.UUID;
import org.interop.javaclisrv.api.PetApiController;
import org.interop.javaclisrv.api.PetApiService;
import org.interop.javaclisrv.api.StoreApiController;
import org.interop.javaclisrv.api.StoreApiService;
import org.interop.javaclisrv.model.NewPet;
import org.interop.javaclisrv.model.Order;
import org.interop.javaclisrv.model.Pet;
import org.interop.javaclisrv.model.PetStatus;
import org.interop.javaclisrv.model.PetStatusUpdate;

public final class Main {
    private static final class InMemoryPetstore implements PetApiService, StoreApiService {
        private long nextPetId = 0;
        private long nextOrderId = 0;
        private final Map<Long, Pet> pets = new TreeMap<>();
        private final Map<Long, Order> orders = new TreeMap<>();

        @Override
        public synchronized ServerResponse<List<Pet>> listPets(
                Integer limit, List<PetStatus> status, UUID xRequestId, ServerRequest request) {
            List<Pet> out = new ArrayList<>();
            for (Pet p : this.pets.values()) {
                if (status != null && !status.isEmpty()) {
                    if (p.status() == null || !status.contains(p.status())) {
                        continue;
                    }
                }
                out.add(p);
            }
            if (limit != null && limit < out.size()) {
                out = new ArrayList<>(out.subList(0, Math.max(0, limit)));
            }
            return ServerResponse.ok(out);
        }

        @Override
        public synchronized ServerResponse<Pet> createPet(NewPet newPet, ServerRequest request) {
            long id = ++this.nextPetId;
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), id, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(id, pet);
            return ServerResponse.created(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> getPetById(Long petId, ServerRequest request) {
            Pet pet = this.pets.get(petId);
            if (pet == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> replacePet(Long petId, NewPet newPet, ServerRequest request) {
            if (!this.pets.containsKey(petId)) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            PetStatus st = newPet.status() != null ? newPet.status() : PetStatus.AVAILABLE;
            List<String> photos = newPet.photoUrls() != null ? newPet.photoUrls() : List.of();
            Pet pet = new Pet(null, newPet.category(), petId, newPet.name(), photos, st, newPet.tags(), null);
            this.pets.put(petId, pet);
            return ServerResponse.ok(pet);
        }

        @Override
        public synchronized ServerResponse<Pet> updatePetStatus(
                Long petId, String ifMatch, PetStatusUpdate body, ServerRequest request) {
            Pet existing = this.pets.get(petId);
            if (existing == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            Pet updated = new Pet(
                existing.birthDate(),
                existing.category(),
                existing.id(),
                existing.name(),
                existing.photoUrls(),
                body.status(),
                existing.tags(),
                existing.weightKg()
            );
            this.pets.put(petId, updated);
            return ServerResponse.ok(updated);
        }

        @Override
        public synchronized ServerResponse<Void> deletePet(Long petId, Boolean hard, ServerRequest request) {
            if (this.pets.remove(petId) == null) {
                throw ApiServerException.notFound("pet " + petId + " not found");
            }
            return ServerResponse.noContent();
        }

        @Override
        public synchronized ServerResponse<Map<String, Integer>> getInventory(ServerRequest request) {
            Map<String, Integer> counts = new LinkedHashMap<>();
            for (Pet p : this.pets.values()) {
                if (p.status() != null) {
                    String k = p.status().getValue();
                    counts.put(k, counts.getOrDefault(k, 0) + 1);
                }
            }
            return ServerResponse.ok(counts);
        }

        @Override
        public synchronized ServerResponse<Order> placeOrder(Order order, ServerRequest request) {
            long id = (order.id() != null && order.id() != 0) ? order.id() : ++this.nextOrderId;
            Order saved = new Order(
                order.complete() != null ? order.complete() : Boolean.TRUE,
                id,
                order.petId(),
                order.quantity(),
                order.shipDate(),
                order.status()
            );
            this.orders.put(id, saved);
            return ServerResponse.ok(saved);
        }
    }

    public static void main(String[] args) throws Exception {
        InMemoryPetstore impl = new InMemoryPetstore();
        ApiRouter router = new ApiRouter(
            new PetApiController(impl),
            new StoreApiController(impl)
        );
        ApiServer server = ApiServer.create("127.0.0.1", 0, router);
        server.start();
        System.out.println("PORT=" + server.port());
        System.out.flush();
        Thread.sleep(600_000L);
    }
}
"#;

    let srv_main_path = java_srv_dir.join("src/main/java/org/interop/javaclisrv/Main.java");
    if let Err(e) = fs::write(&srv_main_path, java_srv_main) {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: format!("failed to write java-server Main.java: {e}"),
        };
    }

    let abs_srv_dir = fs::canonicalize(&java_srv_dir).unwrap_or_else(|_| java_srv_dir.clone());
    let abs_cli_dir = fs::canonicalize(&java_cli_dir).unwrap_or_else(|_| java_cli_dir.clone());
    let srv_classes = abs_srv_dir.join("classes");
    let cli_classes = abs_cli_dir.join("classes");
    let _ = fs::create_dir_all(&srv_classes);
    let _ = fs::create_dir_all(&cli_classes);
    let abs_srv_classes = fs::canonicalize(&srv_classes).unwrap_or_else(|_| srv_classes.clone());
    let abs_cli_classes = fs::canonicalize(&cli_classes).unwrap_or_else(|_| cli_classes.clone());

    let docker_img = docker_java_img.unwrap_or("eclipse-temurin:21-jdk-alpine");
    let uid_gid = crate::current_uid_gid();

    let compile_java_project = |proj_dir: &Path,
                                classes_out: &Path,
                                label: &str|
     -> Result<(), String> {
        let out = if local_javac {
            let mut java_files = Vec::new();
            collect_files_with_ext_rt(&proj_dir.join("src"), "java", &mut java_files);
            java_files.sort();
            Command::new("javac")
                .args(["-d"])
                .arg(classes_out)
                .args(&java_files)
                .output()
                .map_err(|e| format!("failed to invoke local javac for {label}: {e}"))?
        } else {
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "none",
                    "--user",
                    &uid_gid,
                    "-v",
                    &format!("{}:/work", proj_dir.display()),
                    docker_img,
                    "sh",
                    "-c",
                    "find /work/src -name '*.java' | sort > /tmp/jsrc.txt && javac -d /work/classes @/tmp/jsrc.txt",
                ])
                .output()
                .map_err(|e| format!("failed to invoke docker javac for {label}: {e}"))?
        };
        if out.status.success() {
            Ok(())
        } else {
            let snippet = String::from_utf8_lossy(&out.stderr)
                .lines()
                .take(10)
                .collect::<Vec<_>>()
                .join(" | ");
            Err(format!("{label} javac failed: {snippet}"))
        }
    };

    if let Err(e) = compile_java_project(&abs_srv_dir, &abs_srv_classes, "java-server")
        .and_then(|_| compile_java_project(&abs_cli_dir, &abs_cli_classes, "java-cli"))
    {
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: e,
        };
    }

    let docker_container_name = format!("oapi-java-cli-srv-{}", std::process::id());
    let mut srv_child = if local_javac {
        match Command::new("java")
            .args(["-cp"])
            .arg(&abs_srv_classes)
            .arg("org.interop.javaclisrv.Main")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn local java-server: {e}"),
                };
            }
        }
    } else {
        match Command::new("docker")
            .args([
                "run",
                "--rm",
                "--name",
                &docker_container_name,
                "--network",
                "host",
                "--user",
                &uid_gid,
                "-v",
                &format!("{}:/work:ro", abs_srv_dir.display()),
                docker_img,
                "java",
                "-cp",
                "/work/classes",
                "org.interop.javaclisrv.Main",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                return RuntimeTestResult {
                    suite,
                    target: target_label,
                    passed: false,
                    requests_verified: 0,
                    elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    detail: format!("failed to spawn docker java-server: {e}"),
                };
            }
        }
    };

    let stop_srv = |child: &mut std::process::Child| {
        if !local_javac {
            let _ = Command::new("docker")
                .args(["rm", "-f", &docker_container_name])
                .output();
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    let mut bound_port: Option<u16> = None;
    if let Some(stdout) = srv_child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        if reader.read_line(&mut line).is_ok() {
            if let Some(p) = line.trim().strip_prefix("PORT=") {
                bound_port = p.parse::<u16>().ok();
            }
        }
    }
    let Some(port) = bound_port else {
        stop_srv(&mut srv_child);
        return RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            detail: "java-server did not emit PORT=<n>".to_string(),
        };
    };

    let base_url = format!("http://127.0.0.1:{port}");
    let run_cli = |args: &[&str]| -> Result<(i32, String, String), String> {
        let out = if local_javac {
            Command::new("java")
                .args(["-cp"])
                .arg(&abs_cli_classes)
                .arg("org.interop.javacli.Main")
                .args(args)
                .output()
                .map_err(|e| format!("failed to invoke local java-cli: {e}"))?
        } else {
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--network",
                    "host",
                    "--user",
                    &uid_gid,
                    "-v",
                    &format!("{}:/cli:ro", abs_cli_dir.display()),
                    docker_img,
                    "java",
                    "-cp",
                    "/cli/classes",
                    "org.interop.javacli.Main",
                ])
                .args(args)
                .output()
                .map_err(|e| format!("failed to invoke docker java-cli: {e}"))?
        };
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    };

    let res: Result<usize, String> = (|| {
        // 0. --help lists generated subcommands
        let (code, stdout, stderr) = run_cli(&["--help"])?;
        if code != 0 || !stdout.contains("create-pet") || !stdout.contains("list-pets") {
            return Err(format!(
                "--help failed (code={code}): stdout={stdout} stderr={stderr}"
            ));
        }

        // 1. create-pet #1 (JavaDuke, available) with --bearer-token
        let (code, stdout, stderr) = run_cli(&[
            "create-pet",
            "--base-url",
            &base_url,
            "--bearer-token",
            "java-cli-bearer-token",
            "--body-json",
            r#"{"name":"JavaDuke","photoUrls":["https://img.example.com/duke.png"],"status":"available"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #1 failed (code={code}): {stderr}"));
        }
        let p1: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #1 non-JSON stdout: {e} ({stdout})"))?;
        if p1["id"].as_i64() != Some(1)
            || p1["name"].as_str() != Some("JavaDuke")
            || !stdout.contains('\n')
        {
            return Err(format!("create-pet #1 unexpected pretty JSON: {stdout}"));
        }

        // 2. create-pet #2 (JavaFinch, pending) with --api-key (global flags BEFORE subcommand)
        let (code, stdout, stderr) = run_cli(&[
            "--base-url",
            &base_url,
            "--api-key",
            "java-cli-api-key",
            "create-pet",
            "--body-json",
            r#"{"name":"JavaFinch","photoUrls":["https://img.example.com/finch.png"],"status":"pending"}"#,
        ])?;
        if code != 0 {
            return Err(format!("create-pet #2 failed (code={code}): {stderr}"));
        }
        let p2: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("create-pet #2 non-JSON stdout: {e}"))?;
        if p2["id"].as_i64() != Some(2) || p2["name"].as_str() != Some("JavaFinch") {
            return Err(format!("create-pet #2 unexpected payload: {stdout}"));
        }

        // 3. list-pets --query-limit 10 -> 2 pets
        let (code, stdout, stderr) =
            run_cli(&["list-pets", "--base-url", &base_url, "--query-limit", "10"])?;
        if code != 0 {
            return Err(format!("list-pets failed (code={code}): {stderr}"));
        }
        let all: Vec<Value> =
            serde_json::from_str(&stdout).map_err(|e| format!("list-pets non-JSON: {e}"))?;
        if all.len() != 2 {
            return Err(format!("expected 2 pets from list-pets, got {}", all.len()));
        }

        // 4. list-pets --query-status available -> 1 pet (JavaDuke)
        let (code, stdout, stderr) = run_cli(&[
            "list-pets",
            "--base-url",
            &base_url,
            "--query-status",
            "available",
        ])?;
        if code != 0 {
            return Err(format!("filtered list-pets failed (code={code}): {stderr}"));
        }
        let avail: Vec<Value> = serde_json::from_str(&stdout)
            .map_err(|e| format!("filtered list-pets non-JSON: {e}"))?;
        if avail.len() != 1 || avail[0]["name"].as_str() != Some("JavaDuke") {
            return Err(format!("filtered list-pets unexpected: {stdout}"));
        }

        // 5. get-pet-by-id --path-pet-id 1 -> JavaDuke
        let (code, stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
        ])?;
        if code != 0 {
            return Err(format!("get-pet-by-id(1) failed (code={code}): {stderr}"));
        }
        let got: Value =
            serde_json::from_str(&stdout).map_err(|e| format!("get-pet-by-id non-JSON: {e}"))?;
        if got["name"].as_str() != Some("JavaDuke") {
            return Err(format!("get-pet-by-id(1) unexpected: {stdout}"));
        }

        // 6. update-pet-status --path-pet-id 1 --header-if-match '"etag-java-1"' -> sold
        let (code, stdout, stderr) = run_cli(&[
            "update-pet-status",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "1",
            "--header-if-match",
            "\"etag-java-1\"",
            "--body-json",
            r#"{"status":"sold","reason":"adopted via Java 21 CLI"}"#,
        ])?;
        if code != 0 {
            return Err(format!("update-pet-status failed (code={code}): {stderr}"));
        }
        let patched: Value = serde_json::from_str(&stdout)
            .map_err(|e| format!("update-pet-status non-JSON: {e}"))?;
        if patched["status"].as_str() != Some("sold") {
            return Err(format!("update-pet-status unexpected: {stdout}"));
        }

        // 7. delete-pet --path-pet-id 2 --query-hard true -> 204 exit 0
        let (code, _stdout, stderr) = run_cli(&[
            "delete-pet",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
            "--query-hard",
            "true",
        ])?;
        if code != 0 {
            return Err(format!("delete-pet(2) failed (code={code}): {stderr}"));
        }

        // 8. get-pet-by-id --path-pet-id 2 -> 404 non-zero exit code!
        let (code, _stdout, stderr) = run_cli(&[
            "get-pet-by-id",
            "--base-url",
            &base_url,
            "--path-pet-id",
            "2",
        ])?;
        if code == 0 || !stderr.contains("404") {
            return Err(format!(
                "expected non-zero exit code with HTTP 404 on deleted pet #2, got code={code} stderr={stderr}"
            ));
        }

        Ok(8)
    })();

    stop_srv(&mut srv_child);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    match res {
        Ok(reqs) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: true,
            requests_verified: reqs,
            elapsed_ms,
            detail: format!(
                "{reqs} live CLI->HTTP requests verified: generated zero-dep java-cli (JDK 21 java.net.http.HttpClient; --help, create-pet x2, list-pets, filtered list-pets, get-pet-by-id, update-pet-status, delete-pet, 404 non-zero exit) <-> live generated java-server (JDK 21 HttpServer)"
            ),
        },
        Err(e) => RuntimeTestResult {
            suite,
            target: target_label,
            passed: false,
            requests_verified: 0,
            elapsed_ms,
            detail: format!("java-cli <-> java-server failed: {e}"),
        },
    }
}
