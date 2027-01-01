use super::*;
use serde_json::json;
use std::os::fd::AsRawFd;

#[test]
fn docker_proof_needs_a_full_id_private_network_and_exact_port_protocol() -> Result<()> {
    let id = "a".repeat(64);
    let data = json!({
        "Id": id,
        "State": {"Pid": 410, "Running": true, "Paused": false},
        "HostConfig": {"NetworkMode": "compose_default", "Privileged": false, "PublishAllPorts": false},
        "Config": {"ExposedPorts": {"9100/tcp": {}, "9200/udp": {}}},
        "NetworkSettings": {"Ports": {"9100/tcp": null, "9200/udp": null}}
    });
    assert_eq!(container_owner(&data, "tcp", 9100)?, (410, id.clone()));
    assert_eq!(container_owner(&data, "udp", 9200)?, (410, id.clone()));
    assert!(container_owner(&data, "tcp", 9200).is_err());
    assert!(container_owner(&data, "udp", 9100).is_err());
    let group = format!("/system.slice/docker-{id}.scope");
    validate_group(&group, "my-app", Some(&id), "docker:my-app")?;
    assert!(validate_group(&group, "my-app", Some(&"b".repeat(64)), "docker:my-app").is_err());
    assert!(validate_group(&group, "my-app", Some(&id[..12]), "docker:my-app").is_err());
    for (field, value) in [
        ("/Id", json!(id[..12].to_string())),
        ("/HostConfig/NetworkMode", json!("host")),
        ("/HostConfig/NetworkMode", json!("container:second")),
        ("/HostConfig/Privileged", json!(true)),
        ("/HostConfig/PublishAllPorts", json!(true)),
        ("/State/Paused", json!(true)),
        ("/State/Running", json!(false)),
        ("/State/Pid", json!(0)),
        (
            "/NetworkSettings/Ports/9100~1tcp",
            json!([{"HostIp":"0.0.0.0"}]),
        ),
    ] {
        let mut changed = data.clone();
        *changed.pointer_mut(field).unwrap() = value;
        assert!(container_owner(&changed, "tcp", 9100).is_err(), "{field}");
    }
    let mut mapped = data;
    mapped["HostConfig"]["PortBindings"] = json!({"9100/tcp":[{"HostIp":"127.0.0.1"}]});
    container_owner(&mapped, "tcp", 9100)?;
    mapped["HostConfig"]["PortBindings"]["9100/tcp"][0]["HostIp"] = json!("");
    assert!(container_owner(&mapped, "tcp", 9100).is_err());
    Ok(())
}

#[test]
fn proc_tables_require_one_listener_and_the_exact_accepted_peer() -> Result<()> {
    let row = |local: &str, remote: &str, state: &str, socket: u64| {
        format!(" 0: {local}:24E3 {remote} {state} 0:0 00:0 0 65534 0 {socket} 1\n")
    };
    let tables = |v4: &str, v6: &str| [format!("sl address\n{v4}"), format!("sl address\n{v6}")];
    let service = row("0100007F", "00000000:0000", "0A", 9911);
    let any = row("00000000", "00000000:0000", "0A", 9912);
    let udp = row("00000000", "00000000:0000", "07", 9913);
    let v6 = row(
        "00000000000000000000000000000000",
        "00000000000000000000000000000000:0000",
        "0A",
        9914,
    );
    let client = row(
        "0000000000000000FFFF00000100007F",
        "0000000000000000FFFF00000100007F:BA01",
        "01",
        7211,
    );
    assert_eq!(
        inode(&tables(&service, ""), "tcp", 9443, None, false)?,
        9911
    );
    assert_eq!(inode(&tables("", &v6), "tcp", 9443, None, true)?, 9914);
    assert_eq!(inode(&tables(&udp, ""), "udp", 9443, None, true)?, 9913);
    assert_eq!(
        inode(&tables(&service, &client), "tcp", 9443, Some(0xba01), false)?,
        7211
    );
    assert!(inode(&tables(&service, &client), "tcp", 9443, Some(0xba02), false).is_err());
    assert!(inode(&tables(&service, ""), "udp", 9443, None, true).is_err());
    assert!(inode(&tables(&service, ""), "tcp", 9444, None, false).is_err());
    assert!(inode(&tables(&any, ""), "tcp", 9443, None, false).is_err());
    assert!(inode(&tables(&service, &v6), "tcp", 9443, None, true).is_err());
    assert!(inode(&tables(&service.repeat(2), ""), "tcp", 9443, None, false).is_err());
    assert!(inode(&tables(" 0: malformed", ""), "tcp", 9443, None, false).is_err());
    assert!(
        inode(
            &tables(&row("0100007F", "00000000:0000", "0A", 0), ""),
            "tcp",
            9443,
            None,
            false
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn listener_inode_is_owned_by_the_process_and_not_a_different_socket() -> Result<()> {
    let socket = TcpListener::bind((LOOPBACK, 0))?;
    let id = fs::metadata(format!("/proc/self/fd/{}", socket.as_raw_fd()))?.ino();
    let pid = std::process::id();
    assert_eq!(socket_owner(&[pid], id)?, (pid, socket.as_raw_fd()));
    assert!(socket_owner(&[pid], u64::MAX).is_err());
    assert!(read("/proc/self/cgroup", 1).is_err());
    Ok(())
}

#[test]
fn udp_requires_an_exclusive_ipv4_socket_and_the_original_inode() -> Result<()> {
    let socket = UdpSocket::bind((LOOPBACK, 0))?;
    let address = socket.local_addr()?;
    let descriptor: OwnedFd = socket.try_clone()?.into();
    let inode = fs::metadata(format!("/proc/self/fd/{}", socket.as_raw_fd()))?.ino();
    exclusive_udp(&descriptor, inode)?;
    assert!(exclusive_udp(&descriptor, inode.wrapping_add(1)).is_err());
    drop(socket);
    assert!(UdpSocket::bind(address).is_err());
    for option in [libc::SO_REUSEADDR, libc::SO_REUSEPORT] {
        for value in [1i32, 0i32] {
            // SAFETY: this test owns the loopback socket and passes an
            // initialized integer whose lifetime covers this system call.
            let result = unsafe {
                libc::setsockopt(
                    descriptor.as_raw_fd(),
                    libc::SOL_SOCKET,
                    option,
                    (&raw const value).cast(),
                    size_of::<i32>() as libc::socklen_t,
                )
            };
            assert_eq!(result, 0);
            assert_eq!(exclusive_udp(&descriptor, inode).is_ok(), value == 0);
        }
    }
    drop(descriptor);
    let _replacement = UdpSocket::bind(address)?;
    Ok(())
}

#[test]
fn xui_may_route_its_xray_child_but_never_its_admin_process() -> Result<()> {
    let target = "systemd:x-ui-lab.service";
    let executable = Path::new("/usr/local/x-ui/bin/xray-linux-amd64");
    let (identity, xray) = program_identity(target, executable, false)?;
    assert!(xray);
    assert!(!program_identity(target, executable, true)?.1);
    assert_ne!(
        identity,
        program_identity(target, Path::new("/opt/other/xray"), false)?.0
    );
    for rejected in [
        "/usr/local/x-ui/x-ui",
        "/usr/bin/python3",
        "/opt/xray-linux-amd64 (deleted)",
        "xray",
    ] {
        assert!(
            program_identity(target, Path::new(rejected), false).is_err(),
            "{rejected}"
        );
    }
    assert!(!program_identity("docker:my-app", Path::new("/bin/busybox"), true)?.1);
    Ok(())
}
