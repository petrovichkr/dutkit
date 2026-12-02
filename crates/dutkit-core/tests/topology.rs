use dutkit_core::topology::{ForwardDirection, ReviewablePlan, Role, Step, Topology};

fn fixture(nat: bool, placements: [&str; 4]) -> String {
    let mut text = "schema_version = 1\n".to_owned();
    let roles = ["gateway", "compute", "workstation", "bastion"];
    let mut seen = std::collections::BTreeSet::new();
    for host in placements {
        if seen.insert(host) {
            let assigned: Vec<_> = roles.iter().zip(placements).filter_map(|(r, h)| {
                (h == host).then_some(format!("\"{r}\""))
            }).collect();
            text.push_str(&format!("\n[[hosts]]\nid = \"{host}\"\nroles = [{}]\nssh_address = \"{host}.example.test\"\nssh_port = 22\nuser = \"dutkit\"\nuid = 1000\n", assigned.join(",")));
        }
    }
    let [g, c, w, b] = placements;
    for (id, from, to) in [("machine", c, if nat { b } else { g }), ("reverse", g, b), ("engineer", w, c), ("jump", w, b)] {
        text.push_str(&format!("\n[[ssh_access]]\nid = \"{id}\"\ninitiator = \"{from}\"\ntarget = \"{to}\"\nuser = \"{id}\"\nkey_file = \"/home/dutkit/.ssh/{id}\"\nknown_hosts_file = \"/home/dutkit/.ssh/known_hosts\"\n"));
    }
    text.push_str(&format!("\n[[routes]]\nid = \"lab\"\nmode = \"{}\"\ngateway = \"{g}\"\ncompute = \"{c}\"\nworkstation = \"{w}\"\nmcp_port = 8765\nagent_port = 18765\nmachine_access = \"machine\"\nengineer_access = \"engineer\"\n", if nat { "nat" } else { "lan" }));
    if nat {
        text.push_str(&format!("bastion = \"{b}\"\nbastion_mcp_port = 28765\nbastion_ssh_port = 2222\ngateway_access = \"reverse\"\njump_access = \"jump\"\n"));
    }
    text
}

#[test]
fn lan_compute_initiates_loopback_local_forward_and_workstation_uses_compute() {
    let topology = Topology::parse(&fixture(false, ["g", "c", "w", "b"])).unwrap();
    let plan = ReviewablePlan::for_host(&topology, "c").unwrap();
    assert_eq!(plan.host.as_str(), "c");
    assert!(plan.roles.contains(&Role::Compute));
    let ssh = plan.ssh_steps().next().unwrap();
    assert_eq!(ssh.target.as_str(), "g");
    assert_eq!(ssh.forwards[0].direction, ForwardDirection::Local);
    assert!(ssh.arguments.contains(&"127.0.0.1:18765:127.0.0.1:8765".to_owned()));
    assert!(ssh.arguments.contains(&"StrictHostKeyChecking=yes".to_owned()));
    assert!(plan.files.is_empty());
    let workstation = ReviewablePlan::for_host(&topology, "w").unwrap();
    assert!(workstation.ssh_steps().next().unwrap().jump.is_none());
    assert!(!workstation.required_packages.iter().any(|p| p == "openssh-server"));
}

#[test]
fn nat_has_correct_initiators_loopback_reverse_listeners_and_jump() {
    let topology = Topology::parse(&fixture(true, ["g", "c", "w", "b"])).unwrap();
    let gateway = ReviewablePlan::for_host(&topology, "g").unwrap();
    let reverse = gateway.ssh_steps().next().unwrap();
    assert_eq!(reverse.target.as_str(), "b");
    assert_eq!(reverse.forwards[0].direction, ForwardDirection::Remote);
    assert!(reverse.arguments.contains(&"127.0.0.1:28765:127.0.0.1:8765".to_owned()));
    let compute = ReviewablePlan::for_host(&topology, "c").unwrap();
    let connection = compute.ssh_steps().next().unwrap();
    assert_eq!(connection.forwards.len(), 2);
    assert!(connection.arguments.contains(&"127.0.0.1:2222:127.0.0.1:22".to_owned()));
    let workstation = ReviewablePlan::for_host(&topology, "w").unwrap();
    let ssh = workstation.ssh_steps().next().unwrap();
    let jump = ssh.jump.as_ref().unwrap();
    assert_eq!(jump.target.as_str(), "b");
    assert!(jump.arguments.contains(&"127.0.0.1:2222".to_owned()));
    assert!(ssh.arguments.contains(&"HostKeyAlias=c.example.test".to_owned()));
    let bastion = ReviewablePlan::for_host(&topology, "b").unwrap();
    assert_eq!(bastion.ssh_steps().count(), 0);
    assert_eq!(bastion.restrictions.len(), 3);
    for restriction in bastion.restrictions {
        assert!(restriction.deny_shell_exec_subsystems);
        assert!(restriction.gateway_ports_no);
        assert!(restriction.permit_open.iter().chain(&restriction.permit_listen).all(|p| p.starts_with("127.0.0.1:")));
    }
}

#[test]
fn every_role_can_colocate_without_self_tunnels_or_duplicate_runtime() {
    for placement in [["g", "c", "g", "b"], ["g", "c", "c", "b"], ["g", "g", "w", "b"], ["g", "c", "w", "g"], ["all"; 4]] {
        let topology = Topology::parse(&fixture(true, placement)).unwrap();
        for host in placement {
            let plan = ReviewablePlan::for_host(&topology, host).unwrap();
            for step in plan.ssh_steps() {
                assert_ne!(step.initiator, step.target);
            }
            assert!(plan.steps.iter().filter(|s| matches!(s, Step::GatewayRuntime { .. })).count() <= 1);
        }
    }
    let topology = Topology::parse(&fixture(true, ["all"; 4])).unwrap();
    let plan = ReviewablePlan::for_host(&topology, "all").unwrap();
    assert_eq!(plan.ssh_steps().count(), 0);
    assert!(plan.steps.iter().any(|s| matches!(s, Step::AgentEndpoint { port: 8765, .. })));
    assert!(ReviewablePlan::for_host(&topology, "missing").is_err());
}

#[test]
fn rejects_unknown_fields_invalid_syntax_ids_addresses_paths_roles_and_ports() {
    let valid = fixture(true, ["g", "c", "w", "b"]);
    for invalid in [
        valid.replacen("schema_version = 1", "schema_version = 2", 1),
        format!("secret_token = 'DO_NOT_ECHO'\n{valid}"),
        valid.replacen("uid = 1000", "uid = 1000\nexec = 'DO_NOT_ECHO'", 1),
        valid.replace("roles = [\"gateway\"]", "roles = [\"gateway\", \"gateway\"]"),
        valid.replace("roles = [\"gateway\"]", "roles = [\"compute\"]"),
        valid.replace("id = \"g\"", "id = \"bad/id\""),
        valid.replace("g.example.test", "-oProxyCommand=DO_NOT_ECHO"),
        valid.replace("g.example.test", "bad..name"),
        valid.replace("/home/dutkit/.ssh/machine", "/home/../DO_NOT_ECHO"),
        valid.replace("user = \"machine\"", "user = \"a;DO_NOT_ECHO\""),
        valid.replace("mcp_port = 8765", "mcp_port = 0"),
        valid.replace("ssh_port = 22", "ssh_port = 65536"),
        valid.replace("bastion_mcp_port = 28765", "bastion_mcp_port = 2222"),
        valid.replace("bastion = \"b\"\n", ""),
        valid.replace("mode = \"nat\"", "mode = \"auto\""),
        valid.replace("mode = \"nat\"", "mode = \"nat\"\nbind = '0.0.0.0'"),
        "not TOML DO_NOT_ECHO".to_owned(),
        "x".repeat(1_048_577),
    ] {
        let error = Topology::parse(&invalid).unwrap_err();
        assert_eq!(error.to_string(), "invalid topology: check schema, hosts, routes and limits");
        assert!(!format!("{error:?}").contains("DO_NOT_ECHO"));
    }
}

#[test]
fn duplicate_routes_hosts_and_cross_route_actual_host_listener_conflicts_fail() {
    let valid = fixture(true, ["g", "c", "w", "b"]);
    let route = valid.split("[[routes]]").nth(1).unwrap();
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{route}")).is_err());
    let second = route.replace("id = \"lab\"", "id = \"other\"");
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{second}")).is_err());
    assert!(Topology::parse(&valid.replace("id = \"c\"", "id = \"g\"")).is_err());
    assert!(Topology::parse(&valid.replace("bastion_ssh_port = 2222", "bastion_ssh_port = 22")).is_err());
    assert!(Topology::parse(&valid.replace("initiator = \"c\"", "initiator = \"w\"")).is_err());
}

#[test]
fn proposed_example_parses_without_reading_referenced_local_files() {
    let topology = Topology::parse(include_str!("../../../config/topology.example.toml")).unwrap();
    ReviewablePlan::for_host(&topology, "compute").unwrap();
}
