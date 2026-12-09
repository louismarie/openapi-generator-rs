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
fn cli_list_outputs_all_five_targets() {
    let out = Command::new(bin())
        .args(["list", "--short"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("typescript-fetch"));
    assert!(text.contains("typescript-axios"));
    assert!(text.contains("python"));
    assert!(text.contains("go"));
    assert!(text.contains("rust"));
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
    std::fs::write(&bad_spec, r#"{"swagger": "2.0"}"#).unwrap();

    let fail = Command::new(bin())
        .args(["validate", "-i", bad_spec.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!fail.status.success(), "swagger 2.0 must fail validate");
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
        ("python", "openapi_client/__init__.py"),
        ("go", "go.mod"),
        ("rust", "Cargo.toml"),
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
