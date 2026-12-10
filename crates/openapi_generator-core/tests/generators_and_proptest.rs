use openapi_generator_core::{
    build_ir, generate, generate_from_str, load_spec_from_path, parse_spec, validate,
    GeneratorError, GeneratorOptions, LoadOptions, Target,
};
use proptest::prelude::*;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../parity/fixtures")
        .join(name)
}

fn load_fixture(name: &str) -> Value {
    load_spec_from_path(&fixture_path(name), &LoadOptions::default())
        .expect("fixture should load and bundle")
}

#[test]
fn all_30_fixtures_generate_deterministically_for_all_seven_targets() {
    let fixtures = [
        "01_petstore_crud.yaml",
        "02_billing_invoicing.json",
        "03_allof_inheritance.yaml",
        "04_oneof_anyof_discriminator.json",
        "05_nullable_openapi31.yaml",
        "06_nullable_openapi30.json",
        "07_recursive_refs.yaml",
        "08_additional_properties.yaml",
        "09_security_schemes.json",
        "10_multipart_binary.yaml",
        "11_error_responses.yaml",
        "12_reserved_keywords.json",
        "13_issue_tracker.yaml",
        "14_ecommerce_inline_models.json",
        "15_events_webhooks_31.yaml",
        "16_stress_80_endpoints.json",
        "17_multifile_refs/openapi.yaml",
        "18_webhooks_31.yaml",
        "19_deep_polymorphism.json",
        "20_formats_and_edge_cases.yaml",
        "21_stripe_style_payments.yaml",
        "22_github_style_rest.yaml",
        "23_oauth2_and_cookie_auth.yaml",
        "24_openapitools_batch_config/openapi.yaml",
        "25_swagger2_petstore.yaml",
        "26_swagger2_form_and_auth.yaml",
        "27_swagger2_nested_definitions.json",
        "28_kubernetes_crd_style.yaml",
        "29_graphql_gateway_rest_bridge.yaml",
        "30_stress_200_endpoints.json",
    ];
    let opts = GeneratorOptions::default();
    for name in fixtures {
        let doc = load_fixture(name);
        let report = validate(&doc);
        assert!(
            report.is_valid(),
            "fixture {name} failed validation: {:?}",
            report.errors
        );
        for target in Target::ALL {
            let sdk1 = generate(&doc, target, &opts)
                .unwrap_or_else(|e| panic!("{name} ({target}) failed: {e}"));
            let sdk2 = generate(&doc, target, &opts)
                .unwrap_or_else(|e| panic!("{name} ({target}) second run failed: {e}"));
            assert_eq!(sdk1, sdk2, "non-deterministic output for {name} ({target})");
            assert!(!sdk1.files.is_empty(), "{name} ({target}) emitted no files");
            assert!(
                !sdk1.models.is_empty(),
                "{name} ({target}) emitted no models"
            );
            assert!(
                !sdk1.operations.is_empty(),
                "{name} ({target}) emitted no operations"
            );
        }
    }
}

#[test]
fn reserved_keywords_escape_safely_in_all_targets() {
    let doc = load_fixture("12_reserved_keywords.json");
    let opts = GeneratorOptions::default();

    let ts = generate(&doc, Target::TypescriptFetch, &opts).unwrap();
    let ts_job = ts.files.get("models/ImportJob.ts").unwrap();
    assert!(ts_job.contains("_class:"));
    assert!(ts_job.contains("_import:"));
    assert!(ts_job.contains("_default?:"));

    let py = generate(&doc, Target::Python, &opts).unwrap();
    // Module name for `Return` must not be `return.py` (Python keyword in import path)
    assert!(
        !py.files.contains_key("openapi_client/models/return.py"),
        "must not emit keyword module name return.py"
    );
    assert!(py
        .files
        .contains_key("openapi_client/models/model_return.py"));
    let py_job = py.files.get("openapi_client/models/import_job.py").unwrap();
    assert!(py_job.contains("var_from:"));
    assert!(py_job.contains("var_class:"));
    assert!(py_job.contains("var_import:"));
    assert!(py_job.contains("var_self:"));

    let go = generate(&doc, Target::Go, &opts).unwrap();
    let go_job = go.files.get("model_import_job.go").unwrap();
    assert!(go_job.contains("type ImportJob struct"));
    assert!(go_job.contains("Class string `json:\"class\"`"));
    assert!(go_job.contains("From time.Time `json:\"from\"`"));
}

#[test]
fn error_model_renaming_in_typescript_and_error_decoders_in_py_go() {
    let doc = load_fixture("11_error_responses.yaml");
    let opts = GeneratorOptions::default();

    let ts = generate(&doc, Target::TypescriptFetch, &opts).unwrap();
    assert_eq!(
        ts.models.get("Error").map(String::as_str),
        Some("ModelError")
    );
    assert!(ts.files.contains_key("models/ModelError.ts"));

    let py = generate(&doc, Target::Python, &opts).unwrap();
    let py_api = py.files.get("openapi_client/apis/accounts_api.py").unwrap();
    assert!(py_api.contains("error_types="));
    assert!(py_api.contains("\"409\""));
    assert!(py_api.contains("\"default\""));

    let go = generate(&doc, Target::Go, &opts).unwrap();
    let go_api = go.files.get("api_accounts.go").unwrap();
    assert!(go_api.contains("case 409:"));
    assert!(go_api.contains("case 422:"));
}

#[test]
fn package_name_option_respected_for_python_and_go() {
    let doc = load_fixture("01_petstore_crud.yaml");
    let opts = GeneratorOptions {
        package_name: Some("pet_sdk".to_string()),
        ..GeneratorOptions::default()
    };
    let py = generate(&doc, Target::Python, &opts).unwrap();
    assert!(py.files.contains_key("pet_sdk/__init__.py"));
    assert!(py.files.contains_key("pet_sdk/api_client.py"));

    let go = generate(&doc, Target::Go, &opts).unwrap();
    let cfg = go.files.get("configuration.go").unwrap();
    assert!(cfg.contains("package pet_sdk"));
}

#[test]
fn required_direct_cycle_in_go_uses_pointer_indirection() {
    let doc = json!({
        "openapi": "3.0.3",
        "info": { "title": "Cycle", "version": "1.0.0" },
        "paths": {
            "/a": {
                "get": {
                    "operationId": "getA",
                    "responses": {
                        "200": {
                            "description": "ok",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/NodeA" } } }
                        }
                    }
                }
            }
        },
        "components": {
            "schemas": {
                "NodeA": {
                    "type": "object",
                    "required": ["b"],
                    "properties": { "b": { "$ref": "#/components/schemas/NodeB" } }
                },
                "NodeB": {
                    "type": "object",
                    "required": ["a"],
                    "properties": { "a": { "$ref": "#/components/schemas/NodeA" } }
                }
            }
        }
    });
    let go = generate(&doc, Target::Go, &GeneratorOptions::default()).unwrap();
    let a = go.files.get("model_node_a.go").unwrap();
    assert!(
        a.contains("B *NodeB"),
        "cyclic required field must be pointer: {a}"
    );
}

#[test]
fn target_parsing_and_errors() {
    assert_eq!(
        Target::from_name("typescript-fetch").unwrap(),
        Target::TypescriptFetch
    );
    assert_eq!(
        Target::from_name("typescript-axios").unwrap(),
        Target::TypescriptAxios
    );
    assert_eq!(
        Target::from_name("typescript-tanstack-query").unwrap(),
        Target::TypescriptTanstackQuery
    );
    assert_eq!(
        Target::from_name("tanstack-query").unwrap(),
        Target::TypescriptTanstackQuery
    );
    assert_eq!(Target::from_name("python").unwrap(), Target::Python);
    assert_eq!(Target::from_name("go").unwrap(), Target::Go);
    assert_eq!(Target::from_name("rust").unwrap(), Target::Rust);
    assert_eq!(Target::from_name("rust-axum").unwrap(), Target::RustAxum);
    assert_eq!(
        Target::from_name("python-fastapi").unwrap(),
        Target::PythonFastapi
    );
    assert_eq!(Target::from_name("java").unwrap(), Target::Java);
    assert_eq!(Target::from_name("php").unwrap(), Target::Php);
    assert!(matches!(
        Target::from_name("cobol"),
        Err(GeneratorError::UnknownGenerator(_))
    ));
}

#[test]
fn python_pydantic_v2_option_emits_basemodel_and_field_aliases() {
    let doc = load_fixture("02_billing_invoicing.json");
    let mut props = std::collections::BTreeMap::new();
    props.insert("library".to_string(), "pydantic-v2".to_string());
    let opts = GeneratorOptions {
        package_name: Some("billing_pyd".to_string()),
        additional_properties: props,
        ..GeneratorOptions::default()
    };
    let sdk = generate(&doc, Target::Python, &opts).unwrap();
    let money = sdk.files.get("billing_pyd/models/money.py").unwrap();
    assert!(money.contains("class Money(BaseModel):"));
    assert!(money.contains("alias=\"amountMinor\""));
    assert!(money.contains("model_dump(by_alias=True"));
    assert!(money.contains("model_validate(obj)"));
    let pyproject = sdk.files.get("pyproject.toml").unwrap();
    assert!(pyproject.contains("pydantic>=2.0"));
}

#[test]
fn discriminated_union_narrowing_helpers_in_all_five_targets() {
    let doc = load_fixture("19_deep_polymorphism.json");
    let opts = GeneratorOptions::default();

    let tsf = generate(&doc, Target::TypescriptFetch, &opts).unwrap();
    let tsf_doc = tsf.files.get("models/DocumentPayload.ts").unwrap();
    assert!(tsf_doc.contains("export function isDocumentPayloadCreditNote("));
    assert!(tsf_doc.contains("export function instanceOfDocumentPayload("));
    let tsf_notif = tsf.files.get("models/NotificationTarget.ts").unwrap();
    assert!(tsf_notif.contains("export function isNotificationTargetEmail("));

    let tsa = generate(&doc, Target::TypescriptAxios, &opts).unwrap();
    let tsa_api = tsa.files.get("apis/ledger-api.ts").unwrap();
    assert!(tsa_api.contains("Promise<AxiosResponse<"));
    let tsa_doc = tsa.files.get("models/document-payload.ts").unwrap();
    assert!(tsa_doc.contains("export function isDocumentPayloadCreditNote("));

    let py = generate(&doc, Target::Python, &opts).unwrap();
    let py_doc = py
        .files
        .get("openapi_client/models/document_payload.py")
        .unwrap();
    assert!(py_doc.contains("def is_credit_note(self) -> bool:"));
    assert!(py_doc.contains("def as_credit_note(self)"));

    let go = generate(&doc, Target::Go, &opts).unwrap();
    let go_doc = go.files.get("model_document_payload.go").unwrap();
    assert!(go_doc.contains("func (obj *DocumentPayload) IsCreditNote() bool"));
    assert!(go_doc.contains("func (obj *DocumentPayload) AsCreditNote() (*CreditNote, bool)"));

    let rs = generate(&doc, Target::Rust, &opts).unwrap();
    let rs_lib = rs.files.get("src/lib.rs").unwrap();
    assert!(rs_lib.contains("#![forbid(unsafe_code)]"));
    let rs_doc = rs.files.get("src/models/document_payload.rs").unwrap();
    assert!(rs_doc.contains("pub fn is_credit_note(&self) -> bool"));
    assert!(rs_doc.contains("pub fn as_credit_note(&self) -> Option<&crate::models::CreditNote>"));
}

#[test]
fn rust_client_boxes_recursive_models() {
    let doc = load_fixture("07_recursive_refs.yaml");
    let rs = generate(&doc, Target::Rust, &GeneratorOptions::default()).unwrap();
    let cat = rs.files.get("src/models/category.rs").unwrap();
    assert!(cat.contains("Option<Box<crate::models::Category>>"));
}

#[test]
fn stress_fixture_counts_match_expected_contract() {
    let doc = load_fixture("16_stress_80_endpoints.json");
    let expect: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture_path("16_stress_80_endpoints.expect.json")).unwrap(),
    )
    .unwrap();
    let ir = build_ir(&doc).unwrap();
    assert_eq!(ir.models.len(), 120);
    assert_eq!(ir.operations.len(), 80);
    let expected_models = expect["models"].as_array().unwrap();
    assert_eq!(expected_models.len(), 120);
    for m in expected_models {
        let name = m.as_str().unwrap();
        assert!(ir.models.contains_key(name), "missing model {name}");
    }
}

fn arb_prop_name() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("id".to_string()),
        Just("class".to_string()),
        Just("from".to_string()),
        Just("return".to_string()),
        Just("type".to_string()),
        Just("default".to_string()),
        Just("self".to_string()),
        Just("import".to_string()),
        Just("func".to_string()),
        Just("package".to_string()),
        Just("123field".to_string()),
        Just("kebab-name".to_string()),
        Just("snake_case".to_string()),
        "[a-zA-Z_][a-zA-Z0-9_-]{0,12}",
    ]
}

fn arb_schema_leaf() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(json!({"type": "string"})),
        Just(json!({"type": "string", "format": "date"})),
        Just(json!({"type": "string", "format": "date-time"})),
        Just(json!({"type": "string", "format": "uuid"})),
        Just(json!({"type": "string", "format": "decimal"})),
        Just(json!({"type": "string", "format": "binary"})),
        Just(json!({"type": "string", "nullable": true})),
        Just(json!({"type": ["string", "null"]})),
        Just(json!({"type": "integer", "format": "int32"})),
        Just(json!({"type": "integer", "format": "int64"})),
        Just(json!({"type": "number", "format": "double"})),
        Just(json!({"type": "boolean"})),
        Just(json!({"type": "array", "items": {"type": "string"}})),
        Just(json!({"type": "object", "additionalProperties": {"type": "integer"}})),
        Just(json!({"type": "string", "enum": ["alpha", "beta", "class", "default"]})),
    ]
}

fn arb_valid_spec() -> impl Strategy<Value = Value> {
    (
        prop_oneof![Just("3.0.3"), Just("3.1.0")],
        prop::collection::btree_map("[A-Z][a-zA-Z0-9]{1,8}", arb_prop_name(), 1..4),
        prop::collection::vec((arb_prop_name(), arb_schema_leaf(), any::<bool>()), 1..6),
    )
        .prop_map(|(version, model_keys, props)| {
            let mut schemas = Map::new();
            let mut paths = Map::new();
            for (idx, (mname, tag)) in model_keys.into_iter().enumerate() {
                let mut prop_map = Map::new();
                let mut req = Vec::new();
                for (pname, pschema, is_req) in &props {
                    prop_map.insert(pname.clone(), pschema.clone());
                    if *is_req {
                        req.push(Value::String(pname.clone()));
                    }
                }
                schemas.insert(
                    mname.clone(),
                    json!({
                        "type": "object",
                        "required": req,
                        "properties": prop_map,
                    }),
                );
                paths.insert(
                    format!("/items{idx}/{{id}}"),
                    json!({
                        "get": {
                            "operationId": format!("get{mname}{idx}"),
                            "tags": [tag],
                            "parameters": [
                                {"name": "id", "in": "path", "required": true, "schema": {"type": "string"}},
                                {"name": "filter", "in": "query", "schema": {"type": "string"}}
                            ],
                            "responses": {
                                "200": {
                                    "description": "ok",
                                    "content": {
                                        "application/json": {
                                            "schema": {"$ref": format!("#/components/schemas/{mname}")}
                                        }
                                    }
                                }
                            }
                        }
                    }),
                );
            }
            json!({
                "openapi": version,
                "info": {"title": "Fuzz API", "version": "1.0.0"},
                "paths": paths,
                "components": {"schemas": schemas}
            })
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn arbitrary_text_never_panics(input in "\\PC{0,512}") {
        let opts = GeneratorOptions::default();
        if let Ok(doc) = parse_spec(&input) {
            let _ = validate(&doc);
            for target in Target::ALL {
                let _ = generate(&doc, target, &opts);
            }
        }
        for target in Target::ALL {
            let _ = generate_from_str(&input, target, &opts);
        }
    }

    #[test]
    fn adversarial_refs_never_panic(ref_target in "#/[a-zA-Z0-9_~/%.\\-]{0,40}") {
        let doc = json!({
            "openapi": "3.0.3",
            "info": {"title": "RefFuzz", "version": "1.0.0"},
            "paths": {
                "/x": {
                    "get": {
                        "operationId": "opX",
                        "responses": {
                            "200": {
                                "description": "ok",
                                "content": {"application/json": {"schema": {"$ref": ref_target}}}
                            }
                        }
                    }
                }
            },
            "components": {
                "schemas": {
                    "SelfRef": {"$ref": "#/components/schemas/SelfRef"}
                }
            }
        });
        let _ = validate(&doc);
        let opts = GeneratorOptions::default();
        for target in Target::ALL {
            let _ = generate(&doc, target, &opts);
        }
    }

    #[test]
    fn generated_valid_specs_succeed_and_are_deterministic(spec in arb_valid_spec()) {
        let opts = GeneratorOptions::default();
        for target in Target::ALL {
            let a = generate(&spec, target, &opts).expect("valid spec must generate");
            let b = generate(&spec, target, &opts).expect("valid spec must generate deterministically");
            prop_assert_eq!(a, b);
        }
    }

    #[test]
    fn arbitrary_config_text_never_panics(input in "\\PC{0,256}") {
        let _ = openapi_generator_core::parse_openapitools_config(&input, std::path::Path::new("."));
        let _ = openapi_generator_core::parse_generator_config_str(&input, std::path::Path::new("."));
    }

    #[test]
    fn mock_engine_handles_arbitrary_requests_without_panicking(
        method in prop_oneof!["GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "HEAD"],
        path in "/[a-zA-Z0-9_{}/%-]{0,64}",
        query in "[a-zA-Z0-9_=&%-]{0,64}",
        prefer in prop_oneof!["", "code=404", "code=422", "code=999", "invalid"],
        body in "\\PC{0,128}",
    ) {
        let doc = load_fixture("01_petstore_crud.yaml");
        let engine = openapi_generator_core::MockEngine::from_doc(&doc).expect("mock engine");
        let mut headers = std::collections::BTreeMap::new();
        if !prefer.is_empty() {
            headers.insert("prefer".to_string(), prefer.to_string());
        }
        let resp = engine.handle(&openapi_generator_core::MockRequest {
            method: method.to_string(),
            path,
            query,
            headers,
            body,
        });
        prop_assert!((100..=599).contains(&resp.status));
    }
}

#[test]
fn pass4_targets_emit_expected_tanstack_java_php_structures() {
    let doc = load_fixture("01_petstore_crud.yaml");
    let opts = GeneratorOptions::default();

    let tq = generate(&doc, Target::TypescriptTanstackQuery, &opts).unwrap();
    assert!(tq.files.contains_key("tanstack.ts"));
    assert!(tq.files.contains_key("hooks/queryKeys.ts"));
    let pet_hooks = tq.files.get("hooks/PetApiHooks.ts").unwrap();
    assert!(pet_hooks.contains("export function useListPetsQuery"));
    assert!(pet_hooks.contains("export function useCreatePetMutation"));
    assert!(pet_hooks.contains("listPetsQueryOptions"));

    let java = generate(&doc, Target::Java, &opts).unwrap();
    let java_pet = java
        .files
        .get("src/main/java/org/openapitools/client/model/Pet.java")
        .unwrap();
    assert!(java_pet.contains("public record Pet("));
    assert!(java_pet.contains("SERIALIZED_NAME_ID = \"id\""));
    let java_api = java
        .files
        .get("src/main/java/org/openapitools/client/api/PetApi.java")
        .unwrap();
    assert!(java_api.contains("public java.util.List<org.openapitools.client.model.Pet> listPets("));

    let php = generate(&doc, Target::Php, &opts).unwrap();
    let php_pet = php.files.get("lib/Model/Pet.php").unwrap();
    assert!(php_pet.starts_with("<?php\ndeclare(strict_types=1);"));
    assert!(php_pet.contains("final readonly class Pet implements \\JsonSerializable"));
    let php_enum = php.files.get("lib/Model/PetStatus.php").unwrap();
    assert!(php_enum.contains("enum PetStatus: string"));
}

#[test]
fn global_property_and_template_overrides_work_across_all_targets() {
    let doc = load_fixture("01_petstore_crud.yaml");

    // 1. --global-property models emits only models
    let mut gp = std::collections::BTreeMap::new();
    gp.insert("models".to_string(), String::new());
    let opts_models = GeneratorOptions {
        global_properties: gp,
        ..GeneratorOptions::default()
    };
    let ts_models = generate(&doc, Target::TypescriptFetch, &opts_models).unwrap();
    assert!(!ts_models.files.contains_key("runtime.ts"));
    assert!(!ts_models.files.contains_key("apis/PetApi.ts"));
    assert!(ts_models.files.contains_key("models/Pet.ts"));
    assert!(ts_models.operations.is_empty());

    // 2. --global-property models=Pet:Category filters to selected models
    let mut gp_sel = std::collections::BTreeMap::new();
    gp_sel.insert("models".to_string(), "Pet:Category".to_string());
    let opts_sel = GeneratorOptions {
        global_properties: gp_sel,
        ..GeneratorOptions::default()
    };
    let ts_sel = generate(&doc, Target::TypescriptFetch, &opts_sel).unwrap();
    assert!(ts_sel.files.contains_key("models/Pet.ts"));
    assert!(ts_sel.files.contains_key("models/Category.ts"));
    assert!(!ts_sel.files.contains_key("models/Order.ts"));

    // 3. Template overrides inject header, model/api preamble, and custom README across all 5 targets
    let overrides = openapi_generator_core::TemplateOverrides {
        header: Some(
            "Copyright (c) 2026 {{title}} Contributors\nSPDX-License-Identifier: MIT".to_string(),
        ),
        model_preamble: Some("// custom model preamble for {{target}}".to_string()),
        api_preamble: Some("// custom api preamble for {{target}}".to_string()),
        readme: Some(
            "# Custom {{title}} ({{target}}) v{{version}} — {{modelCount}} models".to_string(),
        ),
        extra_files: std::collections::BTreeMap::from([(
            "NOTICE.txt".to_string(),
            "Generated for {{title}} ({{target}})".to_string(),
        )]),
    };
    let opts_tpl = GeneratorOptions {
        template_overrides: overrides,
        ..GeneratorOptions::default()
    };
    for target in Target::ALL {
        let sdk = generate(&doc, target, &opts_tpl).unwrap();
        let readme = sdk.files.get("README.md").expect("README.md present");
        assert!(readme.contains("# Custom Petstore CRUD"));
        assert!(readme.contains(target.name()));
        assert_eq!(
            sdk.files.get("NOTICE.txt").map(String::as_str),
            Some(format!("Generated for Petstore CRUD ({})", target.name()).as_str())
        );
        // Deterministic with overrides applied
        let sdk2 = generate(&doc, target, &opts_tpl).unwrap();
        assert_eq!(sdk, sdk2);
    }
}

#[test]
fn security_path_traversal_and_output_confinement() {
    use openapi_generator_core::{validate_output_rel_path, GeneratedSdk, TemplateOverrides};
    use std::collections::BTreeMap;
    use std::fs;

    // 1. validate_output_rel_path rejects every traversal & malformed relative path
    for bad in [
        "",
        ".",
        "..",
        "../pwn.txt",
        "models/../../pwn.txt",
        "/etc/passwd",
        "models\\..\\..\\pwn.txt",
        "models/ok\0.txt",
        "models/",
    ] {
        assert!(
            matches!(
                validate_output_rel_path(bad),
                Err(GeneratorError::PathTraversal(_))
            ),
            "expected PathTraversal for `{bad}`"
        );
    }
    assert!(validate_output_rel_path("models/Pet.ts").is_ok());

    // 2. Malicious $ref traversal vectors in load_spec_from_path
    let root = std::env::temp_dir().join(format!(
        "openapi-generator-rs-sec-audit-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let spec_dir = root.join("specs");
    fs::create_dir_all(&spec_dir).unwrap();
    fs::write(root.join("outside.yaml"), "type: string\n").unwrap();

    for bad_ref in [
        "../../../../etc/passwd",
        "../../../../definitely_nonexistent_file.yaml",
        "/etc/passwd",
        "..\\..\\..\\etc\\passwd",
        "../outside.yaml",
    ] {
        let entry = spec_dir.join("evil.yaml");
        fs::write(
            &entry,
            format!(
                "openapi: 3.0.3\ninfo:\n  title: Evil\n  version: 1.0.0\npaths: {{}}\ncomponents:\n  schemas:\n    X:\n      $ref: '{bad_ref}'\n"
            ),
        )
        .unwrap();
        let err = load_spec_from_path(&entry, &LoadOptions::default()).unwrap_err();
        assert!(
            matches!(err, GeneratorError::PathTraversal(_)),
            "expected PathTraversal for `{bad_ref}`, got {err:?}"
        );
    }

    // Remote file:// URI rejected as ExternalRef
    let entry_uri = spec_dir.join("evil_uri.yaml");
    fs::write(
        &entry_uri,
        "openapi: 3.0.3\ninfo:\n  title: EvilUri\n  version: 1.0.0\npaths: {}\ncomponents:\n  schemas:\n    X:\n      $ref: 'file:///etc/passwd'\n",
    )
    .unwrap();
    assert!(matches!(
        load_spec_from_path(&entry_uri, &LoadOptions::default()),
        Err(GeneratorError::ExternalRef(_))
    ));

    // 3. Symlink escape inside output directory is rejected by GeneratedSdk::write_to_dir
    let out_dir = root.join("out");
    let outside_dir = root.join("outside_target");
    fs::create_dir_all(&out_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside_dir, out_dir.join("models")).unwrap();
        let mut files = BTreeMap::new();
        files.insert("models/pwn.ts".to_string(), "pwned".to_string());
        let sdk = GeneratedSdk {
            target: "typescript-fetch".to_string(),
            files,
            models: BTreeMap::new(),
            operations: BTreeMap::new(),
            warnings: Vec::new(),
        };
        let err = sdk.write_to_dir(&out_dir).unwrap_err();
        assert!(
            matches!(err, GeneratorError::PathTraversal(_)),
            "expected PathTraversal on symlink escape, got {err:?}"
        );
        assert!(!outside_dir.join("pwn.ts").exists());
    }

    // 4. Malicious extra_files path in TemplateOverrides is rejected during generate()
    let minimal =
        json!({"openapi": "3.0.3", "info": {"title": "T", "version": "1.0.0"}, "paths": {}});
    let bad_tpl_opts = GeneratorOptions {
        template_overrides: TemplateOverrides {
            extra_files: BTreeMap::from([("../../pwn.txt".to_string(), "bad".to_string())]),
            ..TemplateOverrides::default()
        },
        ..GeneratorOptions::default()
    };
    assert!(matches!(
        generate(&minimal, Target::TypescriptFetch, &bad_tpl_opts),
        Err(GeneratorError::PathTraversal(_))
    ));

    // 5. Malicious model/tag/operation names (`../../pwn`) stay strictly confined inside out_dir
    let hostile = load_fixture("31_adversarial_naming_and_keywords.yaml");
    for target in Target::ALL {
        let sdk = generate(&hostile, target, &GeneratorOptions::default()).unwrap();
        sdk.validate_paths().unwrap();
        let target_out = root.join("hostile-out").join(target.name());
        sdk.write_to_dir(&target_out).unwrap();
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn torture_fixtures_31_to_35_and_empty_spec_verify_root_fixes() {
    let opts = GeneratorOptions::default();

    // Fixture 31: adversarial naming, leading digits, keywords, stdlib shadowing, union inline enum
    let f31 = load_fixture("31_adversarial_naming_and_keywords.yaml");
    assert!(validate(&f31).is_valid(), "{:?}", validate(&f31).errors);
    for target in Target::ALL {
        let sdk = generate(&f31, target, &opts).unwrap();
        assert_eq!(sdk, generate(&f31, target, &opts).unwrap());
    }
    let java31 = generate(&f31, Target::Java, &opts).unwrap();
    let java_hostile = java31
        .files
        .get("src/main/java/org/openapitools/client/model/HostileFields.java")
        .unwrap();
    assert!(
        java_hostile.contains("_2faEnabled"),
        "Java leading digit field must be prefixed, not suffixed"
    );
    assert!(!java_hostile.contains(" 2faEnabled_"));

    let go31 = generate(&f31, Target::Go, &opts).unwrap();
    let go_hostile = go31.files.get("model_hostile_fields.go").unwrap();
    assert!(go_hostile.contains("varString string"));
    assert!(go_hostile.contains("varTime time.Time"));
    assert!(go_hostile.contains("AdditionalProperties1"));

    let rs31 = generate(&f31, Target::Rust, &opts).unwrap();
    let rs_union = rs31
        .files
        .get("src/models/union_with_inline_enum.rs")
        .unwrap();
    assert!(rs_union.contains("pub enum UnionWithInlineEnumOneOfEnum"));

    let axum31 = generate(&f31, Target::RustAxum, &opts).unwrap();
    let axum_router = axum31.files.get("src/router.rs").unwrap();
    assert!(axum_router.contains("let _f_req ="));

    // Fixture 32: 3-node cycles, deep nesting, diamond allOf, duplicate scalar oneOf
    let f32 = load_fixture("32_torture_cycles_nesting_and_composition.yaml");
    assert!(validate(&f32).is_valid(), "{:?}", validate(&f32).errors);
    let ir32 = build_ir(&f32).unwrap();
    let diamond = match &ir32.models["DiamondLeaf"].kind {
        openapi_generator_core::ir::ModelKind::Object(o) => o,
        _ => panic!("DiamondLeaf must be an object"),
    };
    let id_prop = diamond.properties.iter().find(|p| p.name == "id").unwrap();
    assert_eq!(
        id_prop.ty.kind,
        openapi_generator_core::ir::TypeKind::String
    );
    assert!(id_prop.read_only, "diamond override must preserve readOnly");
    assert!(
        diamond
            .properties
            .iter()
            .find(|p| p.name == "shared")
            .unwrap()
            .required
    );
    assert!(
        diamond
            .properties
            .iter()
            .find(|p| p.name == "secret")
            .unwrap()
            .required
    );

    let rs32 = generate(&f32, Target::Rust, &opts).unwrap();
    assert!(rs32
        .files
        .get("src/models/cycle_a.rs")
        .unwrap()
        .contains("Box<crate::models::CycleB>"));
    assert!(rs32
        .files
        .get("src/models/cycle_c.rs")
        .unwrap()
        .contains("Box<crate::models::CycleA>"));

    // Fixtures 33 & 34 + literally empty paths:{} and components:{}
    for fname in [
        "33_empty_paths_models_only.yaml",
        "34_empty_components_204_text.yaml",
    ] {
        let doc = load_fixture(fname);
        assert!(
            validate(&doc).is_valid(),
            "{fname}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let sdk = generate(&doc, target, &opts).unwrap();
            assert!(!sdk.files.is_empty());
        }
    }
    let completely_empty = json!({
        "openapi": "3.0.3",
        "info": { "title": "Empty", "version": "1.0.0" },
        "paths": {},
        "components": {}
    });
    for target in Target::ALL {
        let sdk = generate(&completely_empty, target, &opts).unwrap();
        assert!(!sdk.files.is_empty());
    }

    // Fixture 35: Swagger 2.0 basePath "/", collectionFormat pipes/ssv/csv/multi, formData file
    let f35 = load_fixture("35_swagger2_torture_quirks.yaml");
    assert!(validate(&f35).is_valid(), "{:?}", validate(&f35).errors);
    let ir35 = build_ir(&f35).unwrap();
    assert_eq!(ir35.base_path, "https://api.example.com");
    assert!(!ir35.base_path.ends_with('/'));
    let ts35 = generate(&f35, Target::TypescriptFetch, &opts).unwrap();
    let ts_api = ts35.files.get("apis/PetsApi.ts").unwrap();
    assert!(ts_api.contains("COLLECTION_FORMATS['pipes']"));
    assert!(ts_api.contains("COLLECTION_FORMATS['ssv']"));
    assert!(ts_api.contains("COLLECTION_FORMATS['csv']"));
    let py35 = generate(&f35, Target::Python, &opts).unwrap();
    let py_api = py35.files.get("openapi_client/apis/pets_api.py").unwrap();
    assert!(py_api.contains("\"tags_pipes\": \"pipes\""));
    assert!(py_api.contains("\"tags_ssv\": \"ssv\""));
    let go35 = generate(&f35, Target::Go, &opts).unwrap();
    let go_api = go35.files.get("api_pets.go").unwrap();
    assert!(go_api.contains("\"pipes\""));
    assert!(go_api.contains("\"ssv\""));
    let rs35 = generate(&f35, Target::Rust, &opts).unwrap();
    let rs_api = rs35.files.get("src/apis/pets_api.rs").unwrap();
    assert!(rs_api.contains(".join(\"|\")"));
    assert!(rs_api.contains(".join(\" \")"));
}

#[test]
fn mock_server_hardening_and_url_decoding() {
    use openapi_generator_core::{MockEngine, MockRequest, MockServerHandle};
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let doc = json!({
        "openapi": "3.0.3",
        "info": { "title": "DecodeTest", "version": "1.0.0" },
        "paths": {
            "/items/{id}": {
                "get": {
                    "operationId": "getItem",
                    "parameters": [
                        { "name": "id", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "q", "in": "query", "required": false, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "OK",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "required": ["id"],
                                        "properties": { "id": { "type": "string" } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    let engine = MockEngine::from_doc(&doc).unwrap();

    // 1. Path param decoding: %2F -> /, %20 -> space, literal + preserved as +
    let r_slash = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/items/foo%2Fbar".into(),
        ..MockRequest::default()
    });
    assert_eq!(r_slash.status, 200);
    let v_slash: Value = serde_json::from_str(&r_slash.body).unwrap();
    assert_eq!(v_slash["id"], "foo/bar");

    let r_space = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/items/hello%20world".into(),
        ..MockRequest::default()
    });
    assert_eq!(r_space.status, 200);
    let v_space: Value = serde_json::from_str(&r_space.body).unwrap();
    assert_eq!(v_space["id"], "hello world");

    let r_plus = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/items/a+b".into(),
        ..MockRequest::default()
    });
    assert_eq!(r_plus.status, 200);
    let v_plus: Value = serde_json::from_str(&r_plus.body).unwrap();
    assert_eq!(
        v_plus["id"], "a+b",
        "RFC 3986 path segment must preserve '+'"
    );

    // 2. TCP hardening against malformed & oversized requests
    let server = MockServerHandle::spawn(engine, "127.0.0.1", 0, true).unwrap();
    let addr = server.addr();

    let send_raw = |payload: &[u8]| -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(payload).unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };

    // Oversized request line -> 414
    let long_uri = format!(
        "GET /items/{} HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "a".repeat(9000)
    );
    assert!(send_raw(long_uri.as_bytes()).starts_with("HTTP/1.1 414"));

    // Oversized Content-Length -> 413 immediately without OOM
    let huge_cl = b"GET /items/ok HTTP/1.1\r\nHost: localhost\r\nContent-Length: 999999999\r\n\r\n";
    assert!(send_raw(huge_cl).starts_with("HTTP/1.1 413"));

    // Integer-overflow chunked size -> 413 without OOM/panic
    let overflow_chunk = b"GET /items/ok HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n";
    assert!(send_raw(overflow_chunk).starts_with("HTTP/1.1 413"));

    // Malformed request line -> 400
    assert!(send_raw(b"GARBAGE\r\n\r\n").starts_with("HTTP/1.1 400"));

    // Too many headers -> 431
    let mut many_hdrs = String::from("GET /items/ok HTTP/1.1\r\n");
    for i in 0..140 {
        many_hdrs.push_str(&format!("X-H-{i}: v\r\n"));
    }
    many_hdrs.push_str("\r\n");
    assert!(send_raw(many_hdrs.as_bytes()).starts_with("HTTP/1.1 431"));

    // Normal request still succeeds cleanly right after adversarial traffic
    let ok = send_raw(b"GET /items/foo%2Fbar HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(ok.starts_with("HTTP/1.1 200"));
    assert!(ok.contains("\"foo/bar\""));
}

#[test]
fn diff_optional_to_required_and_enum_addition_vs_removal() {
    use openapi_generator_core::diff_docs;

    let base = json!({
        "openapi": "3.0.3",
        "info": { "title": "DiffAudit", "version": "1.0.0" },
        "components": {
            "schemas": {
                "Item": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string" },
                        "note": { "type": "string" },
                        "tags": {
                            "type": "array",
                            "items": { "type": "string", "enum": ["a", "b"] }
                        }
                    }
                }
            }
        },
        "paths": {
            "/items": {
                "post": {
                    "operationId": "createItem",
                    "parameters": [
                        {
                            "name": "mode",
                            "in": "query",
                            "required": false,
                            "schema": { "type": "string", "enum": ["fast", "safe"] }
                        },
                        {
                            "name": "reqParam",
                            "in": "query",
                            "required": true,
                            "schema": { "type": "string" }
                        },
                        {
                            "name": "ids",
                            "in": "query",
                            "style": "form",
                            "explode": false,
                            "schema": { "type": "array", "items": { "type": "string" } }
                        }
                    ],
                    "requestBody": {
                        "required": false,
                        "content": {
                            "application/json": {
                                "schema": { "$ref": "#/components/schemas/Item" }
                            }
                        }
                    },
                    "responses": { "200": { "description": "ok" } }
                }
            }
        }
    });

    // 1. Enum additions (in param AND nested array-of-inline-enum) + required->optional param = NON-BREAKING!
    let mut non_breaking = base.clone();
    non_breaking["components"]["schemas"]["Item"]["properties"]["tags"]["items"]["enum"] =
        json!(["a", "b", "c"]);
    non_breaking["paths"]["/items"]["post"]["parameters"][0]["schema"]["enum"] =
        json!(["fast", "safe", "turbo"]);
    non_breaking["paths"]["/items"]["post"]["parameters"][1]["required"] = json!(false);
    let r_nb = diff_docs(&base, &non_breaking).unwrap();
    assert!(
        !r_nb.has_breaking(),
        "enum additions and required->optional param must not trigger breaking false positives: {:?}",
        r_nb.breaking
    );
    assert!(r_nb
        .non_breaking
        .iter()
        .any(|c| c.code == "enum-value-added"));
    assert!(r_nb
        .non_breaking
        .iter()
        .any(|c| c.code == "param-made-optional"));

    // 2. Optional->required (field, param, body) + enum removal + enum param nullability + style change = BREAKING!
    let mut breaking = base.clone();
    breaking["components"]["schemas"]["Item"]["required"] = json!(["id", "note"]);
    breaking["components"]["schemas"]["Item"]["properties"]["tags"]["items"]["enum"] = json!(["a"]);
    breaking["paths"]["/items"]["post"]["parameters"][0]["required"] = json!(true);
    breaking["paths"]["/items"]["post"]["parameters"][0]["schema"]["nullable"] = json!(true);
    breaking["paths"]["/items"]["post"]["parameters"][2]["style"] = json!("pipeDelimited");
    breaking["paths"]["/items"]["post"]["requestBody"]["required"] = json!(true);
    let r_b = diff_docs(&base, &breaking).unwrap();
    let codes: std::collections::BTreeSet<&str> =
        r_b.breaking.iter().map(|c| c.code.as_str()).collect();
    assert!(codes.contains("field-became-required"));
    assert!(codes.contains("enum-value-removed"));
    assert!(codes.contains("param-became-required"));
    assert!(codes.contains("param-nullability-changed"));
    assert!(codes.contains("param-serialization-changed"));
    assert!(codes.contains("body-became-required"));
}

#[test]
fn pass5_openapi31_typescript_zod_and_go_server_targets() {
    let opts = GeneratorOptions::default();

    // Target parsing for both new targets + aliases
    assert_eq!(
        Target::from_name("typescript-zod").unwrap(),
        Target::TypescriptZod
    );
    assert_eq!(Target::from_name("zod").unwrap(), Target::TypescriptZod);
    assert_eq!(Target::from_name("go-server").unwrap(), Target::GoServer);
    assert_eq!(Target::ALL.len(), 26);

    // Fixture 36: OpenAPI 3.1.0 JSON Schema 2020-12 full feature coverage
    let f36 = load_fixture("36_openapi31_json_schema_2020_12.yaml");
    assert!(validate(&f36).is_valid(), "{:?}", validate(&f36).errors);
    let ir36 = build_ir(&f36).unwrap();
    assert_eq!(
        ir36.json_schema_dialect.as_deref(),
        Some("https://spec.openapis.org/oas/3.1/dialect/base")
    );
    assert!(ir36.models.contains_key("Identifier"));
    assert!(ir36.models.contains_key("TagTree"));
    assert!(ir36.models.contains_key("LocalMetric"));
    assert!(ir36.operations.iter().any(|op| op.is_webhook));

    // Verify all 12 targets generate deterministically for fixtures 36..=40
    for rel in [
        "36_openapi31_json_schema_2020_12.yaml",
        "37_security_all_schemes_and_optout.yaml",
        "38_multipart_upload_and_sse.yaml",
        "39_multifile_openapi31_bundle/openapi.yaml",
        "40_enterprise_cloud_platform_31.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify typescript-zod emits idiomatic Zod schemas + constraints + recursive z.lazy
    let zod36 = generate(&f36, Target::TypescriptZod, &opts).unwrap();
    let telemetry_ts = zod36.files.get("models/TelemetryRecord.ts").unwrap();
    assert!(telemetry_ts.contains("z.literal('2026-01')"));
    assert!(telemetry_ts.contains("z.literal(31)"));
    assert!(telemetry_ts.contains("z.literal(true)"));
    assert!(telemetry_ts.contains("z.tuple(["));
    assert!(telemetry_ts.contains(".nullable()"));
    assert!(telemetry_ts.contains("z.infer<typeof TelemetryRecordSchema>"));
    let tag_tree_ts = zod36.files.get("models/TagTree.ts").unwrap();
    assert!(tag_tree_ts.contains("z.lazy(() =>"));
    assert!(tag_tree_ts.contains(".regex(new RegExp("));
    let metric_ts = zod36.files.get("models/LocalMetric.ts").unwrap();
    assert!(metric_ts.contains(".gt(0)"));
    assert!(metric_ts.contains(".lt(10000)"));

    // Verify typescript-zod respects security: [] opt-out in fixture 37
    let f37 = load_fixture("37_security_all_schemes_and_optout.yaml");
    let zod37 = generate(&f37, Target::TypescriptZod, &opts).unwrap();
    let pub_api = zod37.files.get("apis/PublicApi.ts").unwrap();
    assert!(pub_api.contains("security: [],"));
    let auth_ts = zod37.files.get("auth.ts").unwrap();
    assert!(auth_ts.contains("createBearerAuthHeaders"));
    assert!(auth_ts.contains("createBasicAuthHeaders"));
    assert!(auth_ts.contains("createApiKeyAuth"));
    assert!(auth_ts.contains("createOAuth2Headers"));

    // Verify go-server emits Go 1.22 pattern ServeMux routing + Validate() + auth helpers
    let f01 = load_fixture("01_petstore_crud.yaml");
    let go_srv01 = generate(&f01, Target::GoServer, &opts).unwrap();
    assert!(go_srv01.files.get("go.mod").unwrap().contains("go 1.22"));
    let pet_api_go = go_srv01.files.get("api_pet.go").unwrap();
    assert!(pet_api_go.contains("\"GET /pets/{petId}\""));
    assert!(pet_api_go.contains("r.PathValue(\"petId\")"));
    assert!(pet_api_go.contains("DecodeJSONRequest"));
    let srv_go = go_srv01.files.get("server.go").unwrap();
    assert!(srv_go.contains("DefaultErrorHandler"));
    assert!(srv_go.contains("ExtractBearerAuth"));
    assert!(srv_go.contains("ExtractAPIKey"));
    assert!(srv_go.contains("ExtractBasicAuth"));
    assert!(srv_go.contains("ExtractOAuth2Auth"));

    let go_srv36 = generate(&f36, Target::GoServer, &opts).unwrap();
    let metric_go = go_srv36.files.get("model_local_metric.go").unwrap();
    assert!(metric_go.contains("func (o *LocalMetric) Validate() error"));
}

#[test]
fn pass6_python_httpx_java_server_and_fixtures_41_to_45() {
    let opts = GeneratorOptions::default();

    // Target parsing + aliases
    assert_eq!(
        Target::from_name("python-httpx").unwrap(),
        Target::PythonHttpx
    );
    assert_eq!(Target::from_name("httpx").unwrap(), Target::PythonHttpx);
    assert_eq!(
        Target::from_name("python-async").unwrap(),
        Target::PythonHttpx
    );
    assert_eq!(
        Target::from_name("java-server").unwrap(),
        Target::JavaServer
    );
    assert_eq!(
        Target::from_name("java21-server").unwrap(),
        Target::JavaServer
    );
    assert_eq!(Target::ALL.len(), 26);

    // Verify all 14 targets generate deterministically for fixtures 41..=45
    for rel in [
        "41_pagination_rfc7807_problems.yaml",
        "42_polymorphic_webhooks_catalog.yaml",
        "43_graphql_jsonrpc_ndjson_batch.yaml",
        "44_oauth2_pkce_apikey_matrix.yaml",
        "45_massive_microservices_31.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify fixture 45 scale (50+ schemas, 40+ operations, webhooks, recursive trees)
    let f45 = load_fixture("45_massive_microservices_31.yaml");
    let ir45 = build_ir(&f45).unwrap();
    assert!(
        ir45.models.len() >= 50,
        "expected >=50 models in fixture 45, got {}",
        ir45.models.len()
    );
    assert!(
        ir45.operations.len() >= 40,
        "expected >=40 operations in fixture 45, got {}",
        ir45.operations.len()
    );
    assert!(ir45.operations.iter().any(|op| op.is_webhook));

    // Verify python-httpx emits async def, AsyncApiClient, HttpxTransport, StdlibAsyncTransport,
    // auth helpers, TypedDict + Pydantic-v2-compatible dataclass models, and OpenAPI 3.1 Literal/tuple
    let f36 = load_fixture("36_openapi31_json_schema_2020_12.yaml");
    let pyh36 = generate(&f36, Target::PythonHttpx, &opts).unwrap();
    let api_client_py = pyh36.files.get("openapi_client/api_client.py").unwrap();
    assert!(api_client_py.contains("class AsyncApiClient:"));
    assert!(api_client_py.contains("class HttpxTransport:"));
    assert!(api_client_py.contains("class StdlibAsyncTransport:"));
    assert!(api_client_py.contains("async def call_api("));
    let cfg_py = pyh36.files.get("openapi_client/configuration.py").unwrap();
    assert!(cfg_py.contains("class BearerAuth:"));
    assert!(cfg_py.contains("class ApiKeyAuth:"));
    assert!(cfg_py.contains("class BasicAuth:"));
    let telemetry_py = pyh36
        .files
        .get("openapi_client/models/telemetry_record.py")
        .unwrap();
    assert!(telemetry_py.contains("_t.Literal[\"2026-01\"]"));
    assert!(telemetry_py.contains("tuple["));
    assert!(telemetry_py.contains("class TelemetryRecordDict(_t.TypedDict, total=False):"));
    assert!(telemetry_py.contains("def model_validate("));
    assert!(telemetry_py.contains("def model_dump("));

    // Verify python-httpx also supports library=pydantic-v2
    let mut pyd_props = std::collections::BTreeMap::new();
    pyd_props.insert("library".to_string(), "pydantic-v2".to_string());
    let pyd_opts = GeneratorOptions {
        additional_properties: pyd_props,
        ..GeneratorOptions::default()
    };
    let pyh_pyd = generate(&f36, Target::PythonHttpx, &pyd_opts).unwrap();
    let telemetry_pyd = pyh_pyd
        .files
        .get("openapi_client/models/telemetry_record.py")
        .unwrap();
    assert!(telemetry_pyd.contains("from pydantic import BaseModel, ConfigDict, Field"));

    // Verify java-server emits JDK 21 HttpServer, virtual threads, ApiRouter, *ApiService, *ApiController
    let f01 = load_fixture("01_petstore_crud.yaml");
    let jsrv01 = generate(&f01, Target::JavaServer, &opts).unwrap();
    let server_java = jsrv01
        .files
        .get("src/main/java/org/openapitools/server/ApiServer.java")
        .unwrap();
    assert!(server_java.contains("com.sun.net.httpserver.HttpServer"));
    assert!(server_java.contains("newVirtualThreadPerTaskExecutor"));
    let router_java = jsrv01
        .files
        .get("src/main/java/org/openapitools/server/ApiRouter.java")
        .unwrap();
    assert!(router_java.contains("implements HttpHandler"));
    let pet_svc = jsrv01
        .files
        .get("src/main/java/org/openapitools/server/api/PetApiService.java")
        .unwrap();
    assert!(pet_svc.contains("public interface PetApiService"));
    assert!(pet_svc.contains("ServerResponse<"));
    let pet_ctrl = jsrv01
        .files
        .get("src/main/java/org/openapitools/server/api/PetApiController.java")
        .unwrap();
    assert!(pet_ctrl.contains("router.register(\"GET\", \"/pets/{petId}\""));
}

#[test]
fn pass7_typescript_node_server_php_server_and_fixtures_46_to_50() {
    let opts = GeneratorOptions::default();

    // Target parsing + aliases
    assert_eq!(
        Target::from_name("typescript-node-server").unwrap(),
        Target::TypescriptNodeServer
    );
    assert_eq!(
        Target::from_name("ts-node-server").unwrap(),
        Target::TypescriptNodeServer
    );
    assert_eq!(
        Target::from_name("node-server").unwrap(),
        Target::TypescriptNodeServer
    );
    assert_eq!(Target::from_name("php-server").unwrap(), Target::PhpServer);
    assert_eq!(Target::from_name("php8-server").unwrap(), Target::PhpServer);
    assert_eq!(Target::ALL.len(), 26);

    // Verify all 16 targets generate deterministically for fixtures 46..=50
    for rel in [
        "46_payments_idempotency_ledger.yaml",
        "47_iot_telemetry_device_twin.yaml",
        "48_healthcare_fhir_clinical.yaml",
        "49_multitenant_saas_iam_rbac.yaml",
        "50_workflow_automation_platform_31.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify fixture 50 scale (55+ schemas, webhooks, recursive graph, const tags, prefixItems)
    let f50 = load_fixture("50_workflow_automation_platform_31.yaml");
    let ir50 = build_ir(&f50).unwrap();
    assert!(
        ir50.models.len() >= 55,
        "expected >=55 models in fixture 50, got {}",
        ir50.models.len()
    );
    assert!(ir50.operations.iter().any(|op| op.is_webhook));

    // Verify typescript-node-server emits zero-dep node:http runtime, handler interfaces,
    // createServer(handlers), JSON body validation & readOnly fields preserved in ToJSON
    let f01 = load_fixture("01_petstore_crud.yaml");
    let ts_srv = generate(&f01, Target::TypescriptNodeServer, &opts).unwrap();
    let pkg_json = ts_srv.files.get("package.json").unwrap();
    assert!(pkg_json.contains("\"dependencies\": {}"));
    let rt_ts = ts_srv.files.get("runtime.ts").unwrap();
    assert!(rt_ts.contains("from 'node:http'"));
    assert!(rt_ts.contains("IncomingMessage"));
    assert!(rt_ts.contains("ServerResponse"));
    assert!(rt_ts.contains("validateRequiredObject"));
    let srv_ts = ts_srv.files.get("server.ts").unwrap();
    assert!(srv_ts.contains("export function createServer("));
    assert!(srv_ts.contains("export interface ServerHandlers"));
    let pet_api_ts = ts_srv.files.get("apis/PetApi.ts").unwrap();
    assert!(pet_api_ts.contains("export interface PetApiHandler"));
    assert!(pet_api_ts.contains("registerPetApiRoutes"));
    let pet_model_ts = ts_srv.files.get("models/Pet.ts").unwrap();
    assert!(
        pet_model_ts.contains("'id': value['id']"),
        "server model ToJSON must preserve readOnly fields like id"
    );

    // Verify php-server emits strict PHP 8.3 router, handler interfaces, controllers, autoloader,
    // zero Composer runtime deps, and DTOs with both fromArray() and toArray()
    let php_srv = generate(&f01, Target::PhpServer, &opts).unwrap();
    let composer = php_srv.files.get("composer.json").unwrap();
    assert!(composer.contains("\"php\": \"^8.2 || ^8.3\""));
    assert!(php_srv.files.contains_key("lib/autoload.php"));
    assert!(php_srv.files.contains_key("public/index.php"));
    let router_php = php_srv.files.get("lib/Router.php").unwrap();
    assert!(router_php.contains("declare(strict_types=1);"));
    assert!(router_php.contains("final class Router"));
    let pet_iface = php_srv
        .files
        .get("lib/Api/PetApiHandlerInterface.php")
        .unwrap();
    assert!(pet_iface.contains("interface PetApiHandlerInterface"));
    let pet_ctrl = php_srv.files.get("lib/Api/PetApiController.php").unwrap();
    assert!(pet_ctrl.contains("final class PetApiController"));
    let pet_dto = php_srv.files.get("lib/Model/Pet.php").unwrap();
    assert!(pet_dto.contains("public static function fromArray(array $data): self"));
    assert!(pet_dto.contains("public function toArray(): array"));
}

#[test]
fn pass8_typescript_mcp_server_java_httpclient_and_fixtures_51_to_56() {
    let opts = GeneratorOptions::default();

    // Target parsing + aliases
    assert_eq!(
        Target::from_name("typescript-mcp-server").unwrap(),
        Target::TypescriptMcpServer
    );
    assert_eq!(
        Target::from_name("ts-mcp-server").unwrap(),
        Target::TypescriptMcpServer
    );
    assert_eq!(
        Target::from_name("mcp-server").unwrap(),
        Target::TypescriptMcpServer
    );
    assert_eq!(
        Target::from_name("java-httpclient").unwrap(),
        Target::JavaHttpClient
    );
    assert_eq!(
        Target::from_name("java-native").unwrap(),
        Target::JavaHttpClient
    );
    assert_eq!(Target::ALL.len(), 26);

    // Verify all 18 targets generate deterministically for fixtures 51..=56
    for rel in [
        "51_ai_llm_completions_tools_31.yaml",
        "52_observability_otlp_tracing.yaml",
        "53_ecommerce_cart_checkout_fulfillment.yaml",
        "54_openfinance_psd2_banking.yaml",
        "55_cloud_container_orchestration_31.yaml",
        "56_collab_docs_crdt_comments.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify typescript-mcp-server emits zero-dep MCP JSON-RPC 2.0 server, inputSchema,
    // initialize / tools/list / tools/call & fetch forwarding
    let f01 = load_fixture("01_petstore_crud.yaml");
    let mcp = generate(&f01, Target::TypescriptMcpServer, &opts).unwrap();
    let rt = mcp.files.get("runtime.ts").unwrap();
    assert!(rt.contains("class McpServer"));
    assert!(rt.contains("\"initialize\""));
    assert!(rt.contains("\"tools/list\""));
    assert!(rt.contains("\"tools/call\""));
    assert!(rt.contains("resolveJsonSchema"));
    assert!(mcp.files.contains_key("schemas.ts"));
    let srv = mcp.files.get("server.ts").unwrap();
    assert!(srv.contains("export function createMcpServer("));
    assert!(srv.contains("ALL_MCP_TOOLS"));
    let pet_tools = mcp.files.get("apis/PetApiTools.ts").unwrap();
    assert!(pet_tools.contains("\"listPets\""));
    assert!(pet_tools.contains("\"createPet\""));
    assert!(pet_tools.contains("\"inputSchema\""));

    // Verify java-httpclient emits JDK 21 java.net.http.HttpClient async/sync SDK with
    // CompletableFuture<T>, fluent Builder, virtual threads, and zero external dependencies
    let jhc = generate(&f01, Target::JavaHttpClient, &opts).unwrap();
    let pom = jhc.files.get("pom.xml").unwrap();
    assert!(pom.contains("<maven.compiler.release>21</maven.compiler.release>"));
    assert!(!pom.contains("<dependencies>"));
    let client = jhc
        .files
        .get("src/main/java/org/openapitools/httpclient/ApiClient.java")
        .unwrap();
    assert!(client.contains("java.net.http.HttpClient"));
    assert!(client.contains("CompletableFuture<ApiResponse<String>> sendAsync("));
    assert!(client.contains("public static Builder builder()"));
    assert!(client.contains("newVirtualThreadPerTaskExecutor"));
    let pet_api = jhc
        .files
        .get("src/main/java/org/openapitools/httpclient/api/PetApi.java")
        .unwrap();
    assert!(pet_api.contains(
        "CompletableFuture<java.util.List<org.openapitools.httpclient.model.Pet>> listPetsAsync("
    ));
    assert!(
        pet_api.contains("public java.util.List<org.openapitools.httpclient.model.Pet> listPets(")
    );
    assert!(pet_api.contains("CompletableFuture<ApiResponse<org.openapitools.httpclient.model.Pet>> createPetWithHttpInfoAsync("));
}

#[test]
fn pass9_python_stdlib_server_rust_cli_and_fixtures_57_to_60() {
    let opts = GeneratorOptions::default();

    // Target parsing + aliases
    assert_eq!(
        Target::from_name("python-stdlib-server").unwrap(),
        Target::PythonStdlibServer
    );
    assert_eq!(
        Target::from_name("py-stdlib-server").unwrap(),
        Target::PythonStdlibServer
    );
    assert_eq!(
        Target::from_name("python-server").unwrap(),
        Target::PythonStdlibServer
    );
    assert_eq!(Target::from_name("rust-cli").unwrap(), Target::RustCli);
    assert_eq!(Target::from_name("rs-cli").unwrap(), Target::RustCli);
    assert_eq!(Target::ALL.len(), 26);

    // Verify all 20 targets generate deterministically for fixtures 57..=60
    for rel in [
        "57_autonomous_fleet_telemetry_31.yaml",
        "58_cicd_pipelines_artifacts.yaml",
        "59_multicurrency_billing_subscriptions.yaml",
        "60_knowledge_graph_vector_search_31.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify python-stdlib-server emits zero-dep ThreadingHTTPServer, regex router,
    // @dataclass + TypedDict models, and JSON validation
    let f01 = load_fixture("01_petstore_crud.yaml");
    let py_srv = generate(&f01, Target::PythonStdlibServer, &opts).unwrap();
    let pyproject = py_srv.files.get("pyproject.toml").unwrap();
    assert!(pyproject.contains("requires-python = \">=3.12\""));
    assert!(pyproject.contains("dependencies = []"));
    let server_py = py_srv.files.get("openapi_server/server.py").unwrap();
    assert!(server_py.contains("http.server.ThreadingHTTPServer"));
    assert!(server_py.contains("compile_path_template"));
    assert!(server_py.contains("class ValidationError"));
    let pet_model = py_srv.files.get("openapi_server/models/pet.py").unwrap();
    assert!(pet_model.contains("PetDict = _t.TypedDict("));
    assert!(pet_model.contains("@_dc.dataclass"));
    assert!(pet_model.contains("validate_required_keys"));
    let pet_api = py_srv.files.get("openapi_server/apis/pet_api.py").unwrap();
    assert!(pet_api.contains("class PetApiHandler(_abc.ABC):"));
    assert!(pet_api.contains("def register_pet_api_routes("));

    // Verify rust-cli emits zero-extra-dep standalone binary crate with subcommands & flags
    let rcli = generate(&f01, Target::RustCli, &opts).unwrap();
    let cargo = rcli.files.get("Cargo.toml").unwrap();
    assert!(cargo.contains("[[bin]]"));
    assert!(cargo.contains("serde = "));
    assert!(cargo.contains("serde_json = "));
    assert!(!cargo.contains("reqwest"));
    assert!(!cargo.contains("clap"));
    let main_rs = rcli.files.get("src/main.rs").unwrap();
    assert!(main_rs.contains("#![forbid(unsafe_code)]"));
    let cli_rs = rcli.files.get("src/cli.rs").unwrap();
    assert!(cli_rs.contains("--base-url"));
    assert!(cli_rs.contains("--bearer-token"));
    assert!(cli_rs.contains("--api-key"));
    assert!(cli_rs.contains("--body-json"));
    assert!(cli_rs.contains("\"create-pet\""));
    assert!(cli_rs.contains("\"list-pets\""));
    assert!(cli_rs.contains("\"get-pet-by-id\""));
    assert!(cli_rs.contains("\"delete-pet\""));
    assert!(cli_rs.contains("to_string_pretty"));
}

#[test]
fn pass10_rust_mcp_server_go_cli_arazzo_and_fixtures_61_to_64() {
    use openapi_generator_core::{
        validate_arazzo_path, validate_arazzo_with_sources, validate_single_runtime_expression,
        LoadOptions,
    };
    use std::collections::BTreeMap;

    let opts = GeneratorOptions::default();

    // Target parsing + aliases
    assert_eq!(
        Target::from_name("rust-mcp-server").unwrap(),
        Target::RustMcpServer
    );
    assert_eq!(
        Target::from_name("rs-mcp-server").unwrap(),
        Target::RustMcpServer
    );
    assert_eq!(
        Target::from_name("rust-mcp").unwrap(),
        Target::RustMcpServer
    );
    assert_eq!(Target::from_name("go-cli").unwrap(), Target::GoCli);
    assert_eq!(Target::from_name("golang-cli").unwrap(), Target::GoCli);
    assert_eq!(Target::ALL.len(), 26);

    // Verify all 22 targets generate deterministically for fixtures 61..=64 (including OpenAPI 3.1.1!)
    for rel in [
        "61_energy_grid_smart_metering_311.yaml",
        "62_clinical_trials_ecrf_audit.yaml",
        "63_cloud_kms_envelope_encryption.yaml",
        "64_multitenant_eventbus_webhooks_311.yaml",
    ] {
        let doc = load_fixture(rel);
        assert!(
            validate(&doc).is_valid(),
            "{rel}: {:?}",
            validate(&doc).errors
        );
        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify OpenAPI 3.1.1 document version is preserved in IR
    let f61 = load_fixture("61_energy_grid_smart_metering_311.yaml");
    let ir61 = build_ir(&f61).unwrap();
    assert_eq!(ir61.openapi, "3.1.1");

    // Verify rust-mcp-server emits zero-extra-dep Rust STDIO MCP JSON-RPC 2.0 server
    let f01 = load_fixture("01_petstore_crud.yaml");
    let rmcp = generate(&f01, Target::RustMcpServer, &opts).unwrap();
    let cargo = rmcp.files.get("Cargo.toml").unwrap();
    assert!(cargo.contains("[[bin]]"));
    assert!(cargo.contains("serde = "));
    assert!(cargo.contains("serde_json = "));
    assert!(!cargo.contains("tokio"));
    assert!(!cargo.contains("reqwest"));
    assert!(rmcp
        .files
        .get("src/main.rs")
        .unwrap()
        .contains("#![forbid(unsafe_code)]"));
    let mcp_rs = rmcp.files.get("src/mcp.rs").unwrap();
    assert!(mcp_rs.contains("\"initialize\""));
    assert!(mcp_rs.contains("\"tools/list\""));
    assert!(mcp_rs.contains("\"tools/call\""));
    assert!(mcp_rs.contains("resolve_json_schema"));
    assert!(rmcp.files.contains_key("src/schemas.rs"));
    let pet_tools = rmcp.files.get("src/apis/pet_api.rs").unwrap();
    assert!(pet_tools.contains("createPet"));
    assert!(pet_tools.contains("inputSchema"));

    // Verify go-cli emits zero-external-dep Go 1.22 CLI package with cmd/<pkg>/main.go
    let gcli = generate(&f01, Target::GoCli, &opts).unwrap();
    let gomod = gcli.files.get("go.mod").unwrap();
    assert!(gomod.contains("go 1.22"));
    assert!(!gomod.contains("require "));
    assert!(gcli.files.contains_key("cmd/openapicli/main.go"));
    let runtime_go = gcli.files.get("internal/cli/runtime.go").unwrap();
    assert!(runtime_go.contains("--base-url"));
    assert!(runtime_go.contains("--bearer-token"));
    assert!(runtime_go.contains("--api-key"));
    assert!(runtime_go.contains("--body-json"));
    assert!(runtime_go.contains("json.Indent"));
    let pet_cmds = gcli.files.get("internal/cli/commands_pet.go").unwrap();
    assert!(pet_cmds.contains("\"create-pet\""));
    assert!(pet_cmds.contains("\"list-pets\""));
    assert!(pet_cmds.contains("\"get-pet-by-id\""));
    assert!(pet_cmds.contains("\"--path-pet-id\""));

    // Verify Arazzo 1.0.0 cross-spec validator on fixture file + adversarial malformed inputs
    let arazzo_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../parity/fixtures/arazzo_petstore_workflow.yaml");
    let report = validate_arazzo_path(&arazzo_path, &LoadOptions::default()).unwrap();
    assert!(report.is_valid(), "arazzo errors: {:?}", report.errors);
    assert_eq!(report.sources_count, 1);
    assert_eq!(report.workflows_count, 1);
    assert_eq!(report.steps_count, 3);
    assert!(validate_single_runtime_expression("$response.body#/id").is_ok());
    assert!(validate_single_runtime_expression("$response.body#invalid").is_err());

    // Malformed Arazzo input never panics and returns errors
    let bad_report = validate_arazzo_with_sources(&json!({"arazzo": "9.9.9"}), &BTreeMap::new());
    assert!(!bad_report.is_valid());
}

proptest! {
    #[test]
    fn arazzo_validator_never_panics_on_arbitrary_json_strings(s in ".{0,256}") {
        use openapi_generator_core::{validate_arazzo_with_sources, validate_single_runtime_expression};
        use std::collections::BTreeMap;
        let _ = validate_single_runtime_expression(&s);
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&s) {
            let _ = validate_arazzo_with_sources(&val, &BTreeMap::new());
        }
    }

    #[test]
    fn governance_lint_and_diff_never_panic_on_arbitrary_json(
        raw_a in ".{0,256}",
        raw_b in ".{0,256}",
    ) {
        use openapi_generator_core::{diff_docs, lint_doc};
        if let Ok(va) = serde_json::from_str::<serde_json::Value>(&raw_a) {
            let report = lint_doc(&va, "fuzz.yaml");
            let _ = report.to_sarif();
            if let Ok(vb) = serde_json::from_str::<serde_json::Value>(&raw_b) {
                if let Ok(dr) = diff_docs(&va, &vb) {
                    let _ = dr.to_sarif("fuzz_b.yaml");
                }
            }
        }
    }
}

#[test]
fn pass11_ts_node_cli_php_cli_governance_sarif_and_fixtures_65_to_68() {
    use openapi_generator_core::{diff_docs, lint_doc, LintSeverity};
    use std::collections::BTreeSet;

    let opts = GeneratorOptions::default();

    // Target parsing + aliases + count
    assert_eq!(
        Target::from_name("typescript-node-cli").unwrap(),
        Target::TypescriptNodeCli
    );
    assert_eq!(
        Target::from_name("ts-node-cli").unwrap(),
        Target::TypescriptNodeCli
    );
    assert_eq!(
        Target::from_name("node-cli").unwrap(),
        Target::TypescriptNodeCli
    );
    assert_eq!(Target::from_name("php-cli").unwrap(), Target::PhpCli);
    assert_eq!(Target::from_name("php8-cli").unwrap(), Target::PhpCli);
    assert_eq!(Target::ALL.len(), 26);

    // All 4 new OpenAPI 3.1.1 specs validate cleanly, pass governance lint with 0 findings,
    // and generate deterministically across all 24 targets!
    for rel in [
        "65_cross_border_payments_sepa_311.yaml",
        "66_iiot_digital_twin_telemetry_311.yaml",
        "67_genomic_sequencing_provenance_311.yaml",
        "68_global_customs_tariff_311.yaml",
    ] {
        let doc = load_fixture(rel);
        let vreport = validate(&doc);
        assert!(vreport.is_valid(), "{rel}: {:?}", vreport.errors);
        let ir = build_ir(&doc).unwrap();
        assert_eq!(ir.openapi, "3.1.1", "{rel} should preserve OpenAPI 3.1.1");

        let lreport = lint_doc(&doc, rel);
        assert!(
            lreport.findings.is_empty(),
            "{rel} should pass governance lint cleanly, got: {:?}",
            lreport.findings
        );
        let sarif = lreport.to_sarif();
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(sarif["runs"][0]["results"].as_array().unwrap().len(), 0);

        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify typescript-node-cli emits zero-dep strict TS CLI using built-in fetch
    let f01 = load_fixture("01_petstore_crud.yaml");
    let ts_cli = generate(&f01, Target::TypescriptNodeCli, &opts).unwrap();
    let pkg_json = ts_cli.files.get("package.json").unwrap();
    let pkg: Value = serde_json::from_str(pkg_json).unwrap();
    assert_eq!(pkg["dependencies"].as_object().unwrap().len(), 0);
    assert!(ts_cli.files.contains_key("cli.ts"));
    let rt_ts = ts_cli.files.get("runtime.ts").unwrap();
    assert!(rt_ts.contains("fetch("));
    assert!(rt_ts.contains("--base-url"));
    assert!(rt_ts.contains("--bearer-token"));
    assert!(rt_ts.contains("--api-key"));
    assert!(rt_ts.contains("--body-json"));
    assert!(rt_ts.contains("JSON.stringify(parsed, null, 2)"));
    let pet_ts = ts_cli.files.get("apis/PetApiCommands.ts").unwrap();
    assert!(pet_ts.contains("'create-pet'"));
    assert!(pet_ts.contains("'list-pets'"));
    assert!(pet_ts.contains("'get-pet-by-id'"));
    assert!(pet_ts.contains("'--path-pet-id'"));

    // Verify php-cli emits zero-dep strict PHP 8.3 CLI using stream_context_create / file_get_contents
    let php_cli = generate(&f01, Target::PhpCli, &opts).unwrap();
    let composer = php_cli.files.get("composer.json").unwrap();
    assert!(!composer.contains("ext-curl"));
    let cli_php = php_cli.files.get("cli.php").unwrap();
    assert!(cli_php.starts_with("<?php\ndeclare(strict_types=1);"));
    let rt_php = php_cli.files.get("lib/CliRuntime.php").unwrap();
    assert!(rt_php.starts_with("<?php\ndeclare(strict_types=1);"));
    assert!(rt_php.contains("stream_context_create"));
    assert!(rt_php.contains("file_get_contents"));
    assert!(!rt_php.contains("curl_init"));
    assert!(rt_php.contains("--base-url"));
    assert!(rt_php.contains("--bearer-token"));
    assert!(rt_php.contains("--api-key"));
    assert!(rt_php.contains("--body-json"));
    let pet_php = php_cli.files.get("lib/Api/PetApiCommands.php").unwrap();
    assert!(pet_php.contains("'create-pet'"));
    assert!(pet_php.contains("'list-pets'"));
    assert!(pet_php.contains("'--path-pet-id'"));

    // Governance diff: verify all breaking categories + non-breaking additions + SARIF 2.1.0
    let old_spec = json!({
        "openapi": "3.1.1",
        "info": { "title": "Orders", "version": "1.0.0" },
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer" },
                "apiKeyAuth": { "type": "apiKey", "in": "header", "name": "X-API-Key" }
            },
            "schemas": {
                "Order": {
                    "type": "object",
                    "required": ["id", "status"],
                    "properties": {
                        "id": { "type": "string" },
                        "status": { "type": "string", "enum": ["pending", "paid", "shipped"] },
                        "totalCents": { "type": "integer", "format": "int64" }
                    }
                }
            }
        },
        "paths": {
            "/orders": {
                "get": {
                    "operationId": "listOrders",
                    "security": [{ "bearerAuth": [] }, { "apiKeyAuth": [] }],
                    "responses": {
                        "200": {
                            "description": "ok",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Order" } } }
                        }
                    }
                }
            },
            "/orders/{id}": {
                "delete": {
                    "operationId": "deleteOrder",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": { "204": { "description": "deleted" } }
                }
            }
        }
    });

    let new_spec = json!({
        "openapi": "3.1.1",
        "info": { "title": "Orders", "version": "2.0.0" },
        "components": {
            "securitySchemes": {
                "bearerAuth": { "type": "http", "scheme": "bearer" },
                "apiKeyAuth": { "type": "apiKey", "in": "header", "name": "X-API-Key" }
            },
            "schemas": {
                "Order": {
                    "type": "object",
                    "required": ["id", "status", "tenantId"],
                    "properties": {
                        "id": { "type": "string" },
                        "status": { "type": "string", "enum": ["pending", "paid"] },
                        "tenantId": { "type": "string" },
                        "memo": { "type": "string" }
                    }
                }
            }
        },
        "paths": {
            "/orders": {
                "get": {
                    "operationId": "listOrders",
                    "security": [{ "bearerAuth": [] }],
                    "parameters": [
                        { "name": "region", "in": "query", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": {
                        "200": {
                            "description": "ok",
                            "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Order" } } }
                        }
                    }
                }
            },
            "/health": {
                "get": {
                    "operationId": "health",
                    "responses": { "200": { "description": "ok" } }
                }
            }
        }
    });

    let dreport = diff_docs(&old_spec, &new_spec).unwrap();
    let breaking_codes: BTreeSet<&str> = dreport.breaking.iter().map(|c| c.code.as_str()).collect();
    let non_breaking_codes: BTreeSet<&str> = dreport
        .non_breaking
        .iter()
        .map(|c| c.code.as_str())
        .collect();
    assert!(breaking_codes.contains("endpoint-removed"));
    assert!(breaking_codes.contains("param-required-added"));
    assert!(breaking_codes.contains("required-field-added"));
    assert!(breaking_codes.contains("enum-value-removed"));
    assert!(breaking_codes.contains("field-removed"));
    assert!(breaking_codes.contains("security-requirement-tightened"));
    assert!(non_breaking_codes.contains("endpoint-added"));
    assert!(non_breaking_codes.contains("optional-field-added"));

    let diff_sarif = dreport.to_sarif("orders-v2.yaml");
    assert_eq!(diff_sarif["version"], "2.1.0");
    assert!(diff_sarif["runs"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["ruleId"] == "security-requirement-tightened" && r["level"] == "error"));

    // Governance lint detects all 5 rules with proper severities
    let flawed = json!({
        "openapi": "3.1.1",
        "info": { "title": "Lint Test", "version": "1.0.0" },
        "components": {
            "schemas": {
                "Payload": {
                    "type": "object",
                    "properties": {
                        "qty": { "type": "integer", "example": "ten" }
                    }
                },
                "UnusedDto": {
                    "type": "object",
                    "properties": { "x": { "type": "string" } }
                }
            }
        },
        "paths": {
            "/orders": {
                "post": {
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Payload" } } }
                    },
                    "responses": { "201": { "description": "created" } }
                }
            }
        }
    });
    let lr = lint_doc(&flawed, "flawed.yaml");
    assert!(lr.has_errors());
    assert!(lr.has_warnings());
    assert!(lr.has_at_least(LintSeverity::Error));
    let lrules: BTreeSet<&str> = lr.findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert!(lrules.contains("operation-operation-id"));
    assert!(lrules.contains("operation-error-responses"));
    assert!(lrules.contains("operation-unauthenticated-mutation"));
    assert!(lrules.contains("oas3-unused-component"));
    assert!(lrules.contains("schema-example-type"));
}

#[test]
fn pass12_python_cli_java_cli_mock_rfc7807_and_fixtures_69_to_72() {
    use openapi_generator_core::{lint_doc, MockEngine, MockRequest};

    let opts = GeneratorOptions::default();

    // Target parsing + aliases + count (26 targets)
    assert_eq!(Target::from_name("python-cli").unwrap(), Target::PythonCli);
    assert_eq!(Target::from_name("py-cli").unwrap(), Target::PythonCli);
    assert_eq!(Target::from_name("java-cli").unwrap(), Target::JavaCli);
    assert_eq!(Target::from_name("java21-cli").unwrap(), Target::JavaCli);
    assert_eq!(Target::ALL.len(), 26);

    // All 4 new OpenAPI 3.1.1 specs validate cleanly, pass governance lint with 0 findings,
    // and generate deterministically across all 26 targets!
    for rel in [
        "69_maritime_ais_port_slots_311.yaml",
        "70_drone_utm_airspace_corridors_311.yaml",
        "71_carbon_accounting_scope3_ledger_311.yaml",
        "72_semiconductor_fab_wafer_yield_311.yaml",
    ] {
        let doc = load_fixture(rel);
        let vreport = validate(&doc);
        assert!(vreport.is_valid(), "{rel}: {:?}", vreport.errors);
        let ir = build_ir(&doc).unwrap();
        assert_eq!(ir.openapi, "3.1.1", "{rel} should preserve OpenAPI 3.1.1");

        let lreport = lint_doc(&doc, rel);
        assert!(
            lreport.findings.is_empty(),
            "{rel} should pass governance lint cleanly, got: {:?}",
            lreport.findings
        );
        let sarif = lreport.to_sarif();
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(sarif["runs"][0]["results"].as_array().unwrap().len(), 0);

        for target in Target::ALL {
            let a = generate(&doc, target, &opts).unwrap();
            let b = generate(&doc, target, &opts).unwrap();
            assert_eq!(a, b, "non-deterministic output for {rel} / {target}");
            assert!(!a.files.is_empty());
        }
    }

    // Verify python-cli emits zero-dep Python 3.12+ CLI using argparse + urllib.request
    let f01 = load_fixture("01_petstore_crud.yaml");
    let py_cli = generate(&f01, Target::PythonCli, &opts).unwrap();
    let pyproject = py_cli.files.get("pyproject.toml").unwrap();
    assert!(pyproject.contains("dependencies = []"));
    assert!(pyproject.contains("requires-python = \">=3.12\""));
    assert!(py_cli.files.contains_key("cli.py"));
    let rt_py = py_cli.files.get("openapi_cli/runtime.py").unwrap();
    assert!(rt_py.contains("import argparse"));
    assert!(rt_py.contains("import urllib.request"));
    assert!(rt_py.contains("--base-url"));
    assert!(rt_py.contains("--bearer-token"));
    assert!(rt_py.contains("--api-key"));
    assert!(rt_py.contains("--body-json"));
    assert!(rt_py.contains("json.dumps(parsed, indent=2"));
    let pet_py = py_cli
        .files
        .get("openapi_cli/apis/pet_commands.py")
        .unwrap();
    assert!(pet_py.contains("\"create-pet\""));
    assert!(pet_py.contains("\"list-pets\""));
    assert!(pet_py.contains("\"--path-pet-id\""));

    // Verify java-cli emits zero-dep JDK 21 CLI using java.net.http.HttpClient
    let java_cli = generate(&f01, Target::JavaCli, &opts).unwrap();
    let pom = java_cli.files.get("pom.xml").unwrap();
    assert!(pom.contains("<maven.compiler.release>21</maven.compiler.release>"));
    assert!(pom.contains("<dependencies/>"));
    assert!(java_cli
        .files
        .contains_key("src/main/java/org/openapitools/cli/Main.java"));
    let rt_java = java_cli
        .files
        .get("src/main/java/org/openapitools/cli/CliRuntime.java")
        .unwrap();
    assert!(rt_java.contains("java.net.http.HttpClient"));
    assert!(rt_java.contains("--base-url"));
    assert!(rt_java.contains("--bearer-token"));
    assert!(rt_java.contains("--api-key"));
    assert!(rt_java.contains("--body-json"));
    let pet_java = java_cli
        .files
        .get("src/main/java/org/openapitools/cli/api/PetApiCommands.java")
        .unwrap();
    assert!(pet_java.contains("\"create-pet\""));
    assert!(pet_java.contains("\"list-pets\""));
    assert!(pet_java.contains("\"--path-pet-id\""));

    // Verify built-in MockEngine RFC 7807 401/400/404 + required JSON-body field validation on fixture 69
    let f69 = load_fixture("69_maritime_ais_port_slots_311.yaml");
    let engine = MockEngine::from_doc(&f69).unwrap();

    // 401 Unauthorized without Bearer token
    let unauth = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/vessels".into(),
        ..MockRequest::default()
    });
    assert_eq!(unauth.status, 401);
    assert_eq!(unauth.content_type, "application/problem+json");
    let p401: Value = serde_json::from_str(&unauth.body).unwrap();
    assert_eq!(p401["status"], 401);

    // 200 OK with Bearer token + deterministic synthesis
    let mut auth_hdrs = std::collections::BTreeMap::new();
    auth_hdrs.insert("authorization".into(), "Bearer maritime-tok".into());
    let ok_a = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/vessels".into(),
        headers: auth_hdrs.clone(),
        ..MockRequest::default()
    });
    let ok_b = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/vessels".into(),
        headers: auth_hdrs.clone(),
        ..MockRequest::default()
    });
    assert_eq!(ok_a.status, 200);
    assert_eq!(ok_a.body, ok_b.body, "mock synthesis must be deterministic");
    let parsed_vessels: Value = serde_json::from_str(&ok_a.body).unwrap();
    assert!(parsed_vessels["items"].is_array());

    // 400 RFC 7807 when required JSON body field missing (Idempotency-Key present)
    let mut post_hdrs = auth_hdrs.clone();
    post_hdrs.insert(
        "idempotency-key".into(),
        "4e8f3b2a-91d4-4c5e-a12f-8d9e7c6b5a40".into(),
    );
    let bad_body = engine.handle(&MockRequest {
        method: "POST".into(),
        path: "/ports/NLRTM/slots".into(),
        headers: post_hdrs.clone(),
        body: r#"{"imoNumber":"IMO9811000"}"#.into(),
        ..MockRequest::default()
    });
    assert_eq!(bad_body.status, 400);
    assert_eq!(bad_body.content_type, "application/problem+json");
    let p400: Value = serde_json::from_str(&bad_body.body).unwrap();
    assert_eq!(p400["status"], 400);
    assert!(p400["detail"].as_str().unwrap().contains("slotId"));

    // 201 Created when all required JSON body fields are supplied
    let ok_post = engine.handle(&MockRequest {
        method: "POST".into(),
        path: "/ports/NLRTM/slots".into(),
        headers: post_hdrs,
        body: r#"{"imoNumber":"IMO9811000","slotId":"slot_01","vesselLoaMeters":366.0,"vesselDraftMeters":14.2}"#.into(),
        ..MockRequest::default()
    });
    assert_eq!(ok_post.status, 201);

    // 404 RFC 7807 on unknown route
    let not_found = engine.handle(&MockRequest {
        method: "GET".into(),
        path: "/unknown/route".into(),
        headers: auth_hdrs,
        ..MockRequest::default()
    });
    assert_eq!(not_found.status, 404);
    assert_eq!(not_found.content_type, "application/problem+json");
}
