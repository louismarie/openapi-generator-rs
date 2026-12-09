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
