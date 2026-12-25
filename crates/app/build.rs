use std::env;

fn main() {
    update_key();
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("slint compile");
}

/// Hands the public key for updates to the app (`src/update/signature.rs`). Without a key
/// the app refuses every update, so a release build must not get that far.
fn update_key() {
    let release = env::var_os("SNAPTERN_RELEASE_BUILD").is_some();
    let test_key = env::var("SNAPTERN_TEST_UPDATE_KEY").ok();
    assert!(
        !release || test_key.is_none(),
        "SNAPTERN_TEST_UPDATE_KEY must not be set for a release build"
    );
    let path = test_key.as_deref().unwrap_or("update-key.pub");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let key = text.lines().nth(1).unwrap_or_default().trim();
    let valid = minisign_verify::PublicKey::from_base64(key).is_ok();
    assert!(
        valid || (!release && test_key.is_none()),
        "{path} holds no minisign public key, see docs/RELEASE_SIGNING.md"
    );
    println!("cargo:rerun-if-changed={path}");
    println!("cargo:rerun-if-env-changed=SNAPTERN_RELEASE_BUILD");
    println!("cargo:rerun-if-env-changed=SNAPTERN_TEST_UPDATE_KEY");
    println!(
        "cargo:rustc-env=SNAPTERN_UPDATE_KEY={}",
        if valid { key } else { "" }
    );
}
