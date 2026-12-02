use dutkit_core::{
    os_setup::{ComputeProfile, OsSetupError},
    topology::{ReviewablePlan, Topology},
};

fn lan() -> String {
    let mut text = "schema_version = 1\n".to_owned();
    for (host, role) in [("g", "gateway"), ("c", "compute"), ("w", "workstation")] {
        text.push_str(&format!("\n[[hosts]]\nid = '{host}'\nroles = ['{role}']\nssh_address = '{host}.example.test'\nssh_port = 22\nuser = 'dutkit'\nuid = 1000\n"));
    }
    for (id, from, to) in [("machine", "c", "g"), ("engineer", "w", "c")] {
        text.push_str(&format!("\n[[ssh_access]]\nid = '{id}'\ninitiator = '{from}'\ntarget = '{to}'\nuser = '{id}'\nkey_file = '/home/dutkit/.ssh/{id}'\nknown_hosts_file = '/home/dutkit/.ssh/known_hosts'\n"));
    }
    text.push_str("\n[[routes]]\nid = 'lab'\nmode = 'lan'\ngateway = 'g'\ncompute = 'c'\nworkstation = 'w'\nmcp_port = 8765\nagent_port = 18765\nmachine_access = 'machine'\nengineer_access = 'engineer'\n");
    text
}

#[test]
fn pure_compute_eligibility_uses_the_generated_exact_unit() {
    let topology = Topology::parse(&lan()).unwrap();
    let profile = ComputeProfile::from_topology(&topology, "c").unwrap();
    let plan = ReviewablePlan::for_host(&topology, "c").unwrap();
    assert_eq!(
        format!("systemd/{}", profile.unit().as_str()),
        plan.files[0].path
    );
    for host in ["g", "w", "absent"] {
        assert!(matches!(
            ComputeProfile::from_topology(&topology, host),
            Err(OsSetupError::UnsupportedProfile)
        ));
    }
}

#[test]
fn declared_local_account_is_not_the_remote_transport_account() {
    let topology = Topology::parse(&lan()).unwrap();
    let plan = ReviewablePlan::for_host(&topology, "c").unwrap();
    assert_eq!(plan.ssh_steps().next().unwrap().access.user, "machine");
    // Eligibility obtains the local account from Topology::hosts(), not User=
    // parsing and not the remote SSH account.
    assert!(ComputeProfile::from_topology(&topology, "c").is_ok());
    let changed = lan().replace("user = 'dutkit'\nuid = 1000", "user = 'root'\nuid = 0");
    let topology = Topology::parse(&changed).unwrap();
    assert!(matches!(
        ComputeProfile::from_topology(&topology, "c"),
        Err(OsSetupError::UnsupportedProfile)
    ));
}

#[test]
fn multi_route_and_colocated_profiles_are_rejected_without_observers() {
    let input = lan();
    let route = input
        .split("\n[[routes]]")
        .nth(1)
        .unwrap()
        .replace("id = 'lab'", "id = 'second'")
        .replace("mcp_port = 8765", "mcp_port = 8766")
        .replace("agent_port = 18765", "agent_port = 18766");
    let multi = format!("{input}\n[[routes]]{route}");
    let topology = Topology::parse(&multi).unwrap();
    assert!(matches!(
        ComputeProfile::from_topology(&topology, "c"),
        Err(OsSetupError::UnsupportedProfile)
    ));
    let colocated = input.replace("roles = ['compute']", "roles = ['compute', 'gateway']");
    let topology = Topology::parse(&colocated).unwrap();
    assert!(matches!(
        ComputeProfile::from_topology(&topology, "c"),
        Err(OsSetupError::UnsupportedProfile)
    ));
}

#[test]
fn valid_topology_with_oversized_generated_unit_is_not_an_os_profile() {
    let input = lan()
        .replace("'lab'", &format!("'{}'", "r".repeat(128)))
        .replace("id = 'machine'", &format!("id = '{}'", "a".repeat(100)))
        .replace(
            "machine_access = 'machine'",
            &format!("machine_access = '{}'", "a".repeat(100)),
        );
    let topology = Topology::parse(&input).unwrap();
    assert!(ReviewablePlan::for_host(&topology, "c").is_ok());
    assert!(matches!(
        ComputeProfile::from_topology(&topology, "c"),
        Err(OsSetupError::UnsupportedProfile)
    ));
}
