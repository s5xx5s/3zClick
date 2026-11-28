//! Guards against Arabic UI strings being double-encoded (UTF-8 read as Windows-1256 and saved again).
#[test]
fn ui_strings_are_real_arabic() {
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs")).unwrap();
    for bad in ["ط§ظ„", "ظ‚ظ„", "ظ…", "ط¨"] {
        assert!(!src.contains(bad), "double-encoded Arabic ({bad}) in main.rs");
    }
    for good in ["قلب النص", "إيقاف مؤقت", "خروج", "اختصار قلب النص"] {
        assert!(src.contains(good), "missing UI string {good}");
    }
}
