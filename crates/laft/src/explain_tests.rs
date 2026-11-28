use super::*;

#[test]
fn known_codes_explain_the_problem_and_the_fix_in_any_case() {
    let text = explain("c0901").expect("a configuration code");
    assert!(text.starts_with("C0901: "), "{text}");
    assert!(text.contains("fix: "), "{text}");
    assert!(explain("S003").is_some());
    assert!(explain("KR011").is_some());
    assert!(explain("Z9999").is_none());
}

#[test]
fn every_code_is_listed_once() {
    let mut codes: Vec<&str> = TEXTS.iter().map(|(c, _, _)| *c).collect();
    let all = codes.len();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), all);
}

#[test]
fn every_account_code_of_activation_is_explained() {
    for code in ["C0409", "C0410", "C0411", "C0412", "C0413", "C0416"] {
        assert!(explain(code).is_some(), "{code}");
    }
}

#[test]
fn missing_immutable_root_explains_why_and_how_to_declare_it() {
    let text = explain("C0416").expect("immutable root protection is explained");
    assert!(text.contains("root"), "{text}");
    assert!(text.contains("mutable"), "{text}");
    assert!(text.contains("user root"), "{text}");
}

#[test]
fn configuration_trust_explains_ownership_ancestors_and_the_temporary_override() {
    let text = explain("C1304").expect("configuration trust is explained");
    assert!(text.contains("owned by root"), "{text}");
    assert!(text.contains("ancestor directories"), "{text}");
    assert!(text.contains("symlink targets"), "{text}");
    assert!(text.contains("--allow-unsafe-permissions"), "{text}");
    assert!(
        text.contains("configuration files must be writable only by root (chmod g-w, o-w)"),
        "{text}"
    );
}

#[test]
fn every_overlay_code_is_explained() {
    for code in [
        "C1701", "C1702", "C1703", "C1704", "C1705", "C1706", "C1709", "C1711", "S016",
    ] {
        assert!(explain(code).is_some(), "{code}");
    }
}
