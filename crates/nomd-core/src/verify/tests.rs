/// The orphan-claims query builds holder names as `'session-' || id`.
#[test]
fn holder_format_matches_the_query() {
    assert_eq!(crate::session_holder(7), "session-7");
}
