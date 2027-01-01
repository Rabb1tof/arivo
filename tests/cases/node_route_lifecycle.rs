use super::*;
use crate::runtime::lifecycle_tests::{SANDBOX, publish};

#[tokio::test]
async fn removing_a_suspended_source_releases_the_shadow_or_path_only_on_commit() -> Result<()> {
    for kind in [Kind::Reality, Kind::Http] {
        let scratch = tempfile::tempdir()?;
        let root = scratch.path();
        let host = "shop.test";
        let mut landing = tests::example(Kind::Http, host, "/", 8080, 0);
        landing.editor = None;
        landing.instance = "shop:prod".into();
        let path = if kind == Kind::Http { "/private" } else { "" };
        let mut rule = tests::example(kind, host, path, 9443, 0);
        let editor = rule.editor.as_deref_mut().unwrap();
        editor.spec.target = "app:vpn:prod".into();
        if kind == Kind::Reality {
            editor.shadow = landing.instance.clone();
        }
        let remaining = Table::from([(host.into(), landing)]);
        let mut active = remaining.clone();
        let key = rule.instance.clone();
        active.insert(key.clone(), rule);
        validate(&active)?;
        let reported =
            || -> Result<Table> { Ok(serde_json::from_slice(&fs::read(root.join("published"))?)?) };
        crate::util::write_atomic(
            &root.join("routes.json"),
            serde_json::to_vec(&active)?,
            0o600,
        )?;
        publish(root, &active)?;
        SANDBOX
            .scope(root.into(), async {
                routes::suspend_for_removal(root, "vpn:prod", routes::apply).await?;
                let suspended = routes::list(root)?;
                assert_eq!(reported()?, suspended);
                assert!(suspended[host].enabled && !suspended[&key].enabled);
                assert!(suspended[&key].editor.as_ref().unwrap().spec.enabled);
                assert_eq!(shadows(&suspended).contains(host), kind == Kind::Reality);

                let error = routes::remove_routes(root, "vpn:prod", || {
                    assert_eq!(reported()?, remaining);
                    bail!("failed manifest removal")
                })
                .await
                .unwrap_err();
                assert_eq!(error.to_string(), "failed manifest removal");
                assert_eq!(reported()?, suspended);
                assert_eq!(routes::list(root)?, suspended);

                let removed = routes::remove_routes(root, "vpn:prod", || Ok(())).await?;
                assert_eq!(removed.as_ref(), Some(&remaining));
                let restored = reported()?;
                assert_eq!(restored, remaining);
                assert_eq!(routes::list(root)?, restored);
                assert!(shadows(&restored).is_empty() && restored[host].enabled);
                Ok::<_, anyhow::Error>(())
            })
            .await?;
    }
    Ok(())
}
