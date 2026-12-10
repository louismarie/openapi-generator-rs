use std::path::PathBuf;
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_openapi-generator-rs"))
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../parity/fixtures")
        .join(name)
}

#[test]
fn cli_list_outputs_all_twenty_six_targets() {
    let out = Command::new(bin())
        .args(["list", "--short"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 26);
    assert!(text.contains("typescript-fetch"));
    assert!(text.contains("typescript-axios"));
    assert!(text.contains("typescript-tanstack-query"));
    assert!(text.contains("typescript-zod"));
    assert!(text.contains("typescript-node-server"));
    assert!(text.contains("typescript-node-cli"));
    assert!(text.contains("typescript-mcp-server"));
    assert!(text.contains("python"));
    assert!(text.contains("python-httpx"));
    assert!(text.contains("python-stdlib-server"));
    assert!(text.contains("python-cli"));
    assert!(text.contains("go"));
    assert!(text.contains("go-server"));
    assert!(text.contains("go-cli"));
    assert!(text.contains("rust"));
    assert!(text.contains("rust-axum"));
    assert!(text.contains("rust-cli"));
    assert!(text.contains("rust-mcp-server"));
    assert!(text.contains("python-fastapi"));
    assert!(text.contains("java"));
    assert!(text.contains("java-httpclient"));
    assert!(text.contains("java-server"));
    assert!(text.contains("java-cli"));
    assert!(text.contains("php"));
    assert!(text.contains("php-server"));
    assert!(text.contains("php-cli"));
}

#[test]
fn cli_validate_arazzo_accepts_valid_and_rejects_invalid() {
    let ok = Command::new(bin())
        .args([
            "validate-arazzo",
            fixture("arazzo_petstore_workflow.yaml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "valid Arazzo workflow should pass: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok.stdout);
    assert!(stdout.contains("Valid Arazzo 1.0.0 workflow"));

    let ok_json = Command::new(bin())
        .args([
            "validate-arazzo",
            "--format",
            "json",
            "-i",
            fixture("arazzo_petstore_workflow.yaml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(ok_json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&ok_json.stdout).unwrap();
    assert_eq!(parsed["steps_count"], 3);
    assert_eq!(parsed["errors"].as_array().unwrap().len(), 0);

    let bad_dir = std::env::temp_dir().join("openapi-generator-rs-arazzo-bad");
    let _ = std::fs::create_dir_all(&bad_dir);
    let bad_wf = bad_dir.join("broken_arazzo.yaml");
    std::fs::write(
        &bad_wf,
        "arazzo: 1.0.0\ninfo:\n  title: Bad\n  version: 1.0.0\nsourceDescriptions:\n  - name: s\n    url: ./missing.yaml\nworkflows:\n  - workflowId: w\n    steps:\n      - stepId: a\n        operationId: nope\n        outputs:\n          x: '$response.body#badptr'\n",
    )
    .unwrap();
    let fail = Command::new(bin())
        .args(["validate-arazzo", bad_wf.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!fail.status.success(), "broken Arazzo workflow must fail");
    let _ = std::fs::remove_dir_all(&bad_dir);
}

#[test]
fn cli_validate_accepts_valid_and_rejects_invalid() {
    let ok = Command::new(bin())
        .args([
            "validate",
            "-i",
            fixture("01_petstore_crud.yaml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(ok.status.success(), "valid spec should pass validate");

    let bad_dir = std::env::temp_dir().join("openapi-generator-rs-cli-test-bad");
    let _ = std::fs::create_dir_all(&bad_dir);
    let bad_spec = bad_dir.join("bad.json");
    std::fs::write(&bad_spec, r#"{"swagger": "1.2"}"#).unwrap();

    let fail = Command::new(bin())
        .args(["validate", "-i", bad_spec.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!fail.status.success(), "swagger 1.2 must fail validate");
    let _ = std::fs::remove_dir_all(&bad_dir);
}

#[test]
fn cli_generate_writes_all_five_target_sdks_and_multifile() {
    let base = std::env::temp_dir().join("openapi-generator-rs-cli-gen-test");
    let _ = std::fs::remove_dir_all(&base);
    let spec = fixture("01_petstore_crud.yaml");

    for (target, expected_file) in [
        ("typescript-fetch", "runtime.ts"),
        ("typescript-axios", "common.ts"),
        ("typescript-tanstack-query", "hooks/queryKeys.ts"),
        ("typescript-zod", "auth.ts"),
        ("typescript-node-server", "server.ts"),
        ("typescript-node-cli", "cli.ts"),
        ("typescript-mcp-server", "schemas.ts"),
        ("python", "openapi_client/__init__.py"),
        ("python-httpx", "openapi_client/py.typed"),
        ("python-stdlib-server", "openapi_server/server.py"),
        ("python-cli", "cli.py"),
        ("go", "go.mod"),
        ("go-server", "router.go"),
        ("go-cli", "cmd/openapicli/main.go"),
        ("rust", "Cargo.toml"),
        ("rust-axum", "src/router.rs"),
        ("rust-cli", "src/main.rs"),
        ("rust-mcp-server", "src/mcp.rs"),
        ("python-fastapi", "src/openapi_server/main.py"),
        ("java", "pom.xml"),
        (
            "java-httpclient",
            "src/main/java/org/openapitools/httpclient/ApiClient.java",
        ),
        (
            "java-server",
            "src/main/java/org/openapitools/server/ApiServer.java",
        ),
        ("java-cli", "src/main/java/org/openapitools/cli/Main.java"),
        ("php", "composer.json"),
        ("php-server", "lib/Router.php"),
        ("php-cli", "cli.php"),
    ] {
        let out_dir = base.join(target);
        let res = Command::new(bin())
            .args([
                "generate",
                "-i",
                spec.to_str().unwrap(),
                "-g",
                target,
                "-o",
                out_dir.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            res.status.success(),
            "generate failed for {target}: {}",
            String::from_utf8_lossy(&res.stderr)
        );
        assert!(
            out_dir.join(expected_file).is_file(),
            "expected {expected_file} for {target}"
        );
    }

    // Multi-file spec validate + generate with pydantic-v2
    let mf = fixture("17_multifile_refs/openapi.yaml");
    let val = Command::new(bin())
        .args(["validate", "-i", mf.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        val.status.success(),
        "multifile validate failed: {}",
        String::from_utf8_lossy(&val.stderr)
    );

    let pyd_dir = base.join("python-pydantic");
    let pyd = Command::new(bin())
        .args([
            "generate",
            "-i",
            mf.to_str().unwrap(),
            "-g",
            "python",
            "-p",
            "library=pydantic-v2",
            "-o",
            pyd_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(pyd.status.success());
    let money = std::fs::read_to_string(pyd_dir.join("openapi_client/models/money.py")).unwrap();
    assert!(money.contains("BaseModel"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cli_openapitools_batch_global_property_dry_run_and_templates() {
    let base = std::env::temp_dir().join("openapi-generator-rs-cli-pass2-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let spec = fixture("01_petstore_crud.yaml").canonicalize().unwrap();

    // Custom template directory (-t)
    let tpl_dir = base.join("templates");
    std::fs::create_dir_all(tpl_dir.join("files")).unwrap();
    std::fs::write(
        tpl_dir.join("license_header.txt"),
        "SPDX-License-Identifier: MIT\nCustom Header for {{title}}",
    )
    .unwrap();
    std::fs::write(
        tpl_dir.join("README.mustache"),
        "# Custom SDK: {{title}} ({{target}} / {{packageName}})\n",
    )
    .unwrap();
    std::fs::write(
        tpl_dir.join("files/GENERATED_BY.txt.mustache"),
        "target={{target}} version={{version}}",
    )
    .unwrap();

    // openapitools.json batch config
    let openapitools = serde_json::json!({
        "$schema": "node_modules/@openapitools/openapi-generator-cli/config.schema.json",
        "spaces": 2,
        "generator-cli": {
            "version": "7.10.0",
            "generators": {
                "ts-fetch": {
                    "generatorName": "typescript-fetch",
                    "inputSpec": spec.to_string_lossy(),
                    "output": "./out/ts-fetch",
                    "templateDir": "./templates"
                },
                "py-models": {
                    "generatorName": "python",
                    "inputSpec": spec.to_string_lossy(),
                    "output": "./out/py-models",
                    "globalProperty": "models",
                    "additionalProperties": {
                        "packageName": "pet_models_only"
                    }
                },
                "rust-sdk": {
                    "generatorName": "rust",
                    "inputSpec": spec.to_string_lossy(),
                    "output": "./out/rust-sdk",
                    "packageName": "pet_rust_sdk"
                }
            }
        }
    });
    let ot_path = base.join("openapitools.json");
    std::fs::write(
        &ot_path,
        serde_json::to_string_pretty(&openapitools).unwrap(),
    )
    .unwrap();

    // 1. --dry-run does not create output directories
    let dry = Command::new(bin())
        .args([
            "generate",
            "--openapitools",
            ot_path.to_str().unwrap(),
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(
        dry.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!base.join("out").exists(), "dry-run must not write files");

    // 2. Auto-detect ./openapitools.json with `generate` (zero flags!)
    let auto = Command::new(bin())
        .arg("generate")
        .current_dir(&base)
        .output()
        .unwrap();
    assert!(
        auto.status.success(),
        "auto openapitools.json generate failed: {}",
        String::from_utf8_lossy(&auto.stderr)
    );

    // Check ts-fetch template overrides
    let ts_pet = std::fs::read_to_string(base.join("out/ts-fetch/models/Pet.ts")).unwrap();
    assert!(ts_pet.contains("SPDX-License-Identifier: MIT"));
    assert!(ts_pet.contains("Custom Header for Petstore CRUD"));
    let ts_readme = std::fs::read_to_string(base.join("out/ts-fetch/README.md")).unwrap();
    assert!(ts_readme.contains("# Custom SDK: Petstore CRUD (typescript-fetch"));
    let ts_extra = std::fs::read_to_string(base.join("out/ts-fetch/GENERATED_BY.txt")).unwrap();
    assert_eq!(ts_extra, "target=typescript-fetch version=1.4.0");

    // Check py-models globalProperty=models filtered out APIs & supporting files
    assert!(base
        .join("out/py-models/pet_models_only/models/pet.py")
        .is_file());
    assert!(!base
        .join("out/py-models/pet_models_only/apis/pet_api.py")
        .exists());
    assert!(!base.join("out/py-models/pyproject.toml").exists());

    // Check rust-sdk
    assert!(base.join("out/rust-sdk/Cargo.toml").is_file());
    let cargo_toml = std::fs::read_to_string(base.join("out/rust-sdk/Cargo.toml")).unwrap();
    assert!(cargo_toml.contains("name = \"pet_rust_sdk\""));

    // 3. --generator-key runs only selected entry + -c YAML config + --skip-validate-spec
    let key_run = Command::new(bin())
        .args([
            "batch",
            ot_path.to_str().unwrap(),
            "--generator-key",
            "rust-sdk",
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert!(key_run.status.success());
    let stdout = String::from_utf8_lossy(&key_run.stdout);
    assert!(stdout.contains("[rust-sdk] Cargo.toml"));
    assert!(!stdout.contains("[ts-fetch]"));

    let cfg_yaml = base.join("gen.yaml");
    std::fs::write(
        &cfg_yaml,
        format!(
            "generatorName: go\ninputSpec: {}\noutput: ./out/go-from-cfg\npackageName: petgo\nglobalProperty: models,apis\n",
            spec.display()
        ),
    )
    .unwrap();
    let cfg_run = Command::new(bin())
        .args([
            "generate",
            "-c",
            cfg_yaml.to_str().unwrap(),
            "--skip-validate-spec",
        ])
        .output()
        .unwrap();
    assert!(
        cfg_run.status.success(),
        "config yaml generate failed: {}",
        String::from_utf8_lossy(&cfg_run.stderr)
    );
    assert!(base.join("out/go-from-cfg/model_pet.go").is_file());
    assert!(base.join("out/go-from-cfg/api_pet.go").is_file());
    assert!(!base.join("out/go-from-cfg/go.mod").exists());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cli_diff_detects_breaking_vs_non_breaking_exit_codes() {
    let base = std::env::temp_dir().join("openapi-generator-rs-cli-diff-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let v1 = base.join("v1.json");
    let v2_ok = base.join("v2_ok.json");
    let v2_break = base.join("v2_break.json");

    let base_doc = serde_json::json!({
        "openapi": "3.0.3",
        "info": { "title": "Diff API", "version": "1.0.0" },
        "components": {
            "schemas": {
                "Item": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string" },
                        "state": { "type": "string", "enum": ["open", "closed"] }
                    }
                }
            }
        },
        "paths": {
            "/items": {
                "get": {
                    "operationId": "listItems",
                    "responses": {
                        "200": {
                            "description": "ok",
                            "content": { "application/json": { "schema": { "type": "array", "items": { "$ref": "#/components/schemas/Item" } } } }
                        }
                    }
                }
            }
        }
    });
    std::fs::write(&v1, serde_json::to_string_pretty(&base_doc).unwrap()).unwrap();

    let mut ok_doc = base_doc.clone();
    ok_doc["components"]["schemas"]["Item"]["properties"]["note"] =
        serde_json::json!({"type": "string"});
    std::fs::write(&v2_ok, serde_json::to_string_pretty(&ok_doc).unwrap()).unwrap();

    let mut break_doc = base_doc;
    break_doc["components"]["schemas"]["Item"]["properties"]["state"]["enum"] =
        serde_json::json!(["open"]);
    std::fs::write(&v2_break, serde_json::to_string_pretty(&break_doc).unwrap()).unwrap();

    let res_ok = Command::new(bin())
        .args(["diff", v1.to_str().unwrap(), v2_ok.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        res_ok.status.success(),
        "additive change must exit 0: {}",
        String::from_utf8_lossy(&res_ok.stdout)
    );

    let res_break = Command::new(bin())
        .args([
            "diff",
            v1.to_str().unwrap(),
            v2_break.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(res_break.status.code(), Some(1));
    let parsed: serde_json::Value =
        serde_json::from_slice(&res_break.stdout).expect("valid json diff output");
    assert_eq!(parsed["breaking"][0]["code"], "enum-value-removed");

    // Verify SARIF 2.1.0 output mode on diff
    let res_sarif = Command::new(bin())
        .args([
            "diff",
            v1.to_str().unwrap(),
            v2_break.to_str().unwrap(),
            "--format",
            "sarif",
        ])
        .output()
        .unwrap();
    assert_eq!(res_sarif.status.code(), Some(1));
    let sarif: serde_json::Value =
        serde_json::from_slice(&res_sarif.stdout).expect("valid SARIF 2.1.0 diff output");
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(
        sarif["runs"][0]["results"][0]["ruleId"],
        "enum-value-removed"
    );
    assert_eq!(sarif["runs"][0]["results"][0]["level"], "error");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cli_lint_emits_sarif_210_and_catches_governance_rules() {
    // Clean OpenAPI 3.1.1 production spec exits 0 with 0 SARIF results
    let ok = Command::new(bin())
        .args([
            "lint",
            fixture("65_cross_border_payments_sepa_311.yaml")
                .to_str()
                .unwrap(),
            "--format",
            "sarif",
        ])
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "clean spec should pass lint: {}",
        String::from_utf8_lossy(&ok.stdout)
    );
    let ok_sarif: serde_json::Value =
        serde_json::from_slice(&ok.stdout).expect("valid SARIF 2.1.0 JSON");
    assert_eq!(ok_sarif["version"], "2.1.0");
    assert_eq!(ok_sarif["runs"][0]["results"].as_array().unwrap().len(), 0);

    // Flawed spec triggers all 5 governance rules and exits 1
    let base = std::env::temp_dir().join("openapi-generator-rs-cli-lint-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let bad = base.join("flawed.yaml");
    std::fs::write(
        &bad,
        r#"openapi: 3.1.1
info:
  title: Flawed Governance Spec
  version: 1.0.0
components:
  schemas:
    Item:
      type: object
      properties:
        price:
          type: integer
          example: "free"
    UnusedSchema:
      type: object
      properties:
        id:
          type: string
paths:
  /items:
    post:
      requestBody:
        required: true
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/Item'
      responses:
        '201':
          description: created
"#,
    )
    .unwrap();

    let fail_sarif = Command::new(bin())
        .args(["lint", bad.to_str().unwrap(), "--format", "sarif"])
        .output()
        .unwrap();
    assert_eq!(fail_sarif.status.code(), Some(1));
    let parsed: serde_json::Value =
        serde_json::from_slice(&fail_sarif.stdout).expect("valid SARIF 2.1.0 output");
    assert_eq!(parsed["version"], "2.1.0");
    let rule_ids: std::collections::BTreeSet<String> = parsed["runs"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["ruleId"].as_str().map(str::to_string))
        .collect();
    assert!(rule_ids.contains("operation-operation-id"));
    assert!(rule_ids.contains("operation-error-responses"));
    assert!(rule_ids.contains("operation-unauthenticated-mutation"));
    assert!(rule_ids.contains("oas3-unused-component"));
    assert!(rule_ids.contains("schema-example-type"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cli_bundle_resolves_multifile_and_blocks_traversal_and_validate_catches_lint_errors() {
    let base = std::env::temp_dir().join("openapi-generator-rs-cli-bundle-validate-test");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    // 1. `bundle <spec> -o <out.yaml>` and `<out.json>` on multi-file OpenAPI 3.1 fixture 39
    let entry = fixture("39_multifile_openapi31_bundle/openapi.yaml");
    let out_yaml = base.join("bundled.yaml");
    let out_json = base.join("bundled.json");

    let b_yaml = Command::new(bin())
        .args([
            "bundle",
            entry.to_str().unwrap(),
            "-o",
            out_yaml.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        b_yaml.status.success(),
        "bundle yaml failed: {}",
        String::from_utf8_lossy(&b_yaml.stderr)
    );
    let yaml_text = std::fs::read_to_string(&out_yaml).unwrap();
    assert!(yaml_text.contains("Deployment"));
    assert!(!yaml_text.contains("../schemas/models.yaml"));

    let b_json = Command::new(bin())
        .args([
            "bundle",
            entry.to_str().unwrap(),
            "-o",
            out_json.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        b_json.status.success(),
        "bundle json failed: {}",
        String::from_utf8_lossy(&b_json.stderr)
    );
    let parsed_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out_json).unwrap()).unwrap();
    assert!(parsed_json["components"]["schemas"]["Deployment"].is_object());

    // 2. Positional `validate <spec>` succeeds on bundled output
    let v_ok = Command::new(bin())
        .args(["validate", out_yaml.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        v_ok.status.success(),
        "validate bundled yaml failed: {}",
        String::from_utf8_lossy(&v_ok.stdout)
    );

    // 3. `bundle` strictly blocks `../` path traversal escapes
    let nested = base.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(
        base.join("secret.yaml"),
        "components:\n  schemas:\n    Secret:\n      type: object\n      properties:\n        val:\n          type: string\n",
    )
    .unwrap();
    let escape_spec = nested.join("escape.yaml");
    std::fs::write(
        &escape_spec,
        "openapi: 3.1.0\ninfo:\n  title: Escape\n  version: 1.0.0\npaths: {}\ncomponents:\n  schemas:\n    Leak:\n      $ref: '../secret.yaml#/components/schemas/Secret'\n",
    )
    .unwrap();
    let b_escape = Command::new(bin())
        .args([
            "bundle",
            escape_spec.to_str().unwrap(),
            "-o",
            base.join("leaked.yaml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !b_escape.status.success(),
        "bundle MUST reject ../ path traversal escapes"
    );
    assert!(!base.join("leaked.yaml").exists());

    // 4. `validate <spec>` catches duplicate routes, bad schema types, invalid bounds & dangling refs with locations
    let bad_lint = base.join("lint_errors.yaml");
    std::fs::write(
        &bad_lint,
        r#"openapi: 3.1.0
info:
  title: Bad Lint Spec
  version: 1.0.0
paths:
  /pets/{petId}:
    get:
      operationId: dupOp
      parameters:
        - name: petId
          in: path
          required: true
          schema:
            type: string
      responses:
        '200':
          description: ok
          content:
            application/json:
              schema:
                $ref: '#/components/schemas/MissingModel'
  /pets/{id}:
    get:
      operationId: dupOp
      parameters:
        - name: id
          in: path
          required: true
          schema:
            type: bogus_type
            minLength: 10
            maxLength: 2
      responses:
        '200':
          description: ok
"#,
    )
    .unwrap();
    let v_bad = Command::new(bin())
        .args(["validate", bad_lint.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        !v_bad.status.success(),
        "validate MUST exit non-zero on lint errors"
    );
    let out_txt = String::from_utf8_lossy(&v_bad.stdout);
    assert!(out_txt.contains("duplicate route"), "stdout: {out_txt}");
    assert!(out_txt.contains("not unique"), "stdout: {out_txt}");
    assert!(out_txt.contains("cannot be resolved"), "stdout: {out_txt}");
    assert!(out_txt.contains("bogus_type"), "stdout: {out_txt}");
    assert!(out_txt.contains("minLength"), "stdout: {out_txt}");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cli_mock_positional_spec_port_zero_serves_live_http_and_rfc7807_validation() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::process::Stdio;

    let spec = fixture("69_maritime_ais_port_slots_311.yaml");
    let mut child = Command::new(bin())
        .args(["mock", spec.to_str().unwrap(), "--port", "0", "--quiet"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn openapi-generator-rs mock");

    let stdout = child.stdout.take().expect("mock stdout");
    let mut reader = BufReader::new(stdout);
    let mut banner = String::new();
    reader.read_line(&mut banner).expect("read mock banner");

    let addr = banner
        .split("http://")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .expect("bound host:port in mock banner")
        .to_string();

    let send_raw = |req: &str| -> String {
        let mut stream = TcpStream::connect(&addr).expect("connect to live mock server");
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        resp
    };

    // 1. Missing Bearer auth -> RFC 7807 401
    let r401 = send_raw("GET /vessels HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(r401.starts_with("HTTP/1.1 401 Unauthorized\r\n"), "{r401}");
    assert!(r401.contains("Content-Type: application/problem+json\r\n"));

    // 2. Valid Bearer auth -> 200 JSON synthesized from schema
    let r200 = send_raw(
        "GET /vessels HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer live-tok\r\nConnection: close\r\n\r\n",
    );
    assert!(r200.starts_with("HTTP/1.1 200 OK\r\n"), "{r200}");
    assert!(r200.contains("\"items\""));

    // 3. Missing required JSON-body field -> RFC 7807 400
    let bad_body = r#"{"imoNumber":"IMO9811000"}"#;
    let r400 = send_raw(&format!(
        "POST /ports/NLRTM/slots HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer live-tok\r\nIdempotency-Key: 4e8f3b2a-91d4-4c5e-a12f-8d9e7c6b5a40\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
        bad_body.len()
    ));
    assert!(r400.starts_with("HTTP/1.1 400 Bad Request\r\n"), "{r400}");
    assert!(r400.contains("Content-Type: application/problem+json\r\n"));
    assert!(r400.contains("slotId"));

    // 4. Unknown route -> RFC 7807 404
    let r404 = send_raw(
        "GET /nope HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer live-tok\r\nConnection: close\r\n\r\n",
    );
    assert!(r404.starts_with("HTTP/1.1 404 Not Found\r\n"), "{r404}");
    assert!(r404.contains("Content-Type: application/problem+json\r\n"));

    let _ = child.kill();
    let _ = child.wait();
}
