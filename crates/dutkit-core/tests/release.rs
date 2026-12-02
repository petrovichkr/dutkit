#![cfg(target_os = "linux")]

use dutkit_core::release::plan_release;

#[test]
fn missing_bundle_is_rejected_without_creating_it() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("absent");
    assert!(plan_release(&bundle, &temp.path().join("key"), "x86_64").is_err());
    assert!(!bundle.exists());
}
