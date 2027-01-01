use super::*;

#[test]
fn active_socket_is_insufficient_without_owned_template_and_clean_unit() -> Result<()> {
    let name = socket(29011);
    let report = format!(
        "Id={name}\nActiveState=active\nFragmentPath={TEMPLATE}\nLoadState=loaded\nNeedDaemonReload=no\nDropInPaths=\n"
    );
    assert!(verify(&report, &name, TEMPLATE, true)?);
    assert!(!verify(
        &report.replace("=active", "=inactive"),
        &name,
        TEMPLATE,
        true
    )?);
    for changed in [
        report.replace("=loaded", "=masked"),
        report.replace("=active", "=activating"),
        report.replace("=active", "=deactivating"),
        report.replace("=no", "=yes"),
        report.replace(TEMPLATE, "/run/other.socket"),
        report.replace("DropInPaths=", "DropInPaths=/etc/foreign.conf"),
        report.replace(&name, &socket(29012)),
    ] {
        assert!(verify(&changed, &name, TEMPLATE, true).is_err());
    }
    let missing = format!("Id={name}\nActiveState=inactive\nLoadState=not-found\n");
    assert!(!verify(&missing, &name, TEMPLATE, false)?);
    assert!(verify(&missing, &name, TEMPLATE, true).is_err());
    assert!(verify(&report, &name, TEMPLATE, false).is_err());
    Ok(())
}

#[tokio::test]
async fn publication_keeps_the_receipt_until_both_units_stop_and_preserves_other_ports()
-> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    // Test the transaction boundary through the existing systemctl fixture.
    // Real socket activation and routing are covered by lab_route_guard.py.
    let script = r#"set -eu
cd "$FIXTURE"
for unit do :; done
echo "$*" >> calls
case "$1" in
  enable|disable)
    grep -q '"listen":29123' route-grants.json
    if [ "$1" = enable ]; then touch "$unit.active"; fi ;;
  start) if [ ! -e skip-start ]; then touch "$unit.active"; fi ;;
  --quiet)
    unit=${5#--property=Conflicts=}
    [ "$6" = "--property=After=$unit" ] && [ "$8" = "/usr/bin/true" ]
    if [ ! -e skip-stop ]; then rm -f "$unit.active" "${unit%.socket}.service.active"; fi ;;
  show)
    echo "Id=$unit"
    echo LoadState=loaded
    echo "FragmentPath=/etc/systemd/system/arivo-route-guard@.${unit##*.}"
    echo NeedDaemonReload=no
    if [ -e "$unit.active" ]; then echo ActiveState=active; else echo ActiveState=inactive; fi ;;
  *) exit 2 ;;
esac
"#;
    fs::write(root.join("systemctl.sh"), script)?;
    let first = crate::route_guard::tests::grant();
    let mut second = first.clone();
    second.id = uuid::Uuid::new_v4().to_string();
    second.listen = 30123;
    second.port += 1;
    let prior = Grants::from([(second.id.clone(), second)]);
    let ports = BTreeSet::from([first.listen]);
    let mut next = prior.clone();
    next.insert(first.id.clone(), first);
    crate::gateway::units::FIXTURE
        .scope(root.into(), async {
            fs::write(root.join("skip-start"), "")?;
            assert!(reconcile(root, &ports, &next).await.is_err());
            reconcile(root, &ports, &prior).await?;
            assert_eq!(load(root)?, prior);
            fs::remove_file(root.join("skip-start"))?;
            reconcile(root, &ports, &next).await?;
            assert_eq!(load(root)?, next);
            fs::write(root.join("skip-stop"), "")?;
            assert!(reconcile(root, &ports, &prior).await.is_err());
            assert_eq!(load(root)?, next);
            fs::remove_file(root.join("skip-stop"))?;
            reconcile(root, &ports, &prior).await?;
            assert_eq!(load(root)?, prior);
            let calls = fs::read_to_string(root.join("calls"))?;
            assert!(!calls.contains("30123"));
            assert!(calls.contains("--property=Conflicts=arivo-route-guard@29123.socket"));
            assert!(!calls.contains("disable --now"));
            Ok(())
        })
        .await
}

#[test]
fn publish_complete_units_without_overwriting_foreign_files_or_links() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("unit");
    install(&path, SOCKET)?;
    assert_eq!(fs::read_to_string(&path)?, SOCKET);
    assert!(install(&path, WORKER).is_err());
    assert_eq!(fs::read_to_string(&path)?, SOCKET);
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&path, &link)?;
    assert!(install(&link, WORKER).is_err());
    assert!(fs::symlink_metadata(link)?.is_symlink());
    assert_eq!(fs::read_to_string(path)?, SOCKET);
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    Ok(())
}
