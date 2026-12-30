use super::*;

#[test]
fn accepts_a_complete_set_of_unique_ids_only() -> Result<()> {
    let mut selection = Selection {
        project: "shop".into(),
        engine: "f".repeat(64),
        ids: vec!["a".repeat(64), "b".repeat(64)],
        ..Default::default()
    };
    selection.validate()?;
    selection.ids.push("b".repeat(64));
    assert!(selection.validate().is_err());
    selection.ids.clear();
    assert!(selection.validate().is_err());
    assert!(project_name("../shop").is_err());
    Ok(())
}
