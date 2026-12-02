use dutkit_core::topology::{ForwardDirection, ReviewablePlan, Role, Step, Topology};

fn fixture(nat: bool, placements: [&str; 4]) -> String {
    let mut text = "schema_version = 1\n".to_owned();
    let roles = ["gateway", "compute", "workstation", "bastion"];
    let mut seen = std::collections::BTreeSet::new();
    for host in placements {
        if seen.insert(host) {
            let assigned: Vec<_> = roles
                .iter()
                .zip(placements)
                .filter_map(|(r, h)| (h == host).then_some(format!("\"{r}\"")))
                .collect();
            text.push_str(&format!("\n[[hosts]]\nid = \"{host}\"\nroles = [{}]\nssh_address = \"{host}.example.test\"\nssh_port = 22\nuser = \"dutkit\"\nuid = 1000\n", assigned.join(",")));
        }
    }
    let [g, c, w, b] = placements;
    for (id, from, to) in [
        ("machine", c, if nat { b } else { g }),
        ("reverse", g, b),
        ("engineer", w, c),
        ("jump", w, b),
    ] {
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
    assert!(ssh.forwards[0].listen_address.is_loopback());
    assert!(ssh.forwards[0].destination_address.is_loopback());
    assert!(
        ssh.arguments
            .contains(&"127.0.0.1:18765:127.0.0.1:8765".to_owned())
    );
    assert!(
        ssh.arguments
            .contains(&"StrictHostKeyChecking=yes".to_owned())
    );
    assert_eq!(plan.files.len(), 1);
    let workstation = ReviewablePlan::for_host(&topology, "w").unwrap();
    assert!(workstation.ssh_steps().next().unwrap().jump.is_none());
    assert!(
        !workstation
            .required_packages
            .iter()
            .any(|p| p == "openssh-server")
    );
}

#[test]
fn nat_has_correct_initiators_loopback_reverse_listeners_and_jump() {
    let topology = Topology::parse(&fixture(true, ["g", "c", "w", "b"])).unwrap();
    let gateway = ReviewablePlan::for_host(&topology, "g").unwrap();
    let reverse = gateway.ssh_steps().next().unwrap();
    assert_eq!(reverse.target.as_str(), "b");
    assert_eq!(reverse.forwards[0].direction, ForwardDirection::Remote);
    assert!(
        reverse
            .arguments
            .contains(&"127.0.0.1:28765:127.0.0.1:8765".to_owned())
    );
    let compute = ReviewablePlan::for_host(&topology, "c").unwrap();
    let connection = compute.ssh_steps().next().unwrap();
    assert_eq!(connection.forwards.len(), 2);
    assert!(
        connection
            .arguments
            .contains(&"127.0.0.1:2222:127.0.0.1:22".to_owned())
    );
    let workstation = ReviewablePlan::for_host(&topology, "w").unwrap();
    let ssh = workstation.ssh_steps().next().unwrap();
    let jump = ssh.jump.as_ref().unwrap();
    assert_eq!(jump.target.as_str(), "b");
    assert!(jump.arguments.contains(&"127.0.0.1:2222".to_owned()));
    assert!(
        ssh.arguments
            .contains(&"HostKeyAlias=c.example.test".to_owned())
    );
    let bastion = ReviewablePlan::for_host(&topology, "b").unwrap();
    assert_eq!(bastion.ssh_steps().count(), 0);
    assert_eq!(bastion.restrictions.len(), 3);
    for restriction in bastion.restrictions {
        assert!(restriction.deny_shell_exec_subsystems);
        assert!(restriction.gateway_ports_no);
        assert_eq!(restriction.max_sessions, 0);
        assert!(!restriction.permit_tty);
        assert!(!restriction.allow_agent_forwarding);
        assert!(!restriction.x11_forwarding);
        assert!(!restriction.permit_tunnel);
        assert!(
            restriction
                .authorized_key_options()
                .contains(&"restrict".to_owned())
        );
        assert!(
            restriction
                .permit_open
                .iter()
                .chain(&restriction.permit_listen)
                .all(|p| p.starts_with("127.0.0.1:"))
        );
    }
}

#[test]
fn every_role_can_colocate_without_self_tunnels_or_duplicate_runtime() {
    for placement in [
        ["g", "c", "g", "b"],
        ["g", "c", "c", "b"],
        ["g", "g", "w", "b"],
        ["g", "c", "w", "g"],
        ["all"; 4],
    ] {
        let topology = Topology::parse(&fixture(true, placement)).unwrap();
        for host in placement {
            let plan = ReviewablePlan::for_host(&topology, host).unwrap();
            for step in plan.ssh_steps() {
                assert_ne!(step.initiator, step.target);
            }
            assert!(
                plan.steps
                    .iter()
                    .filter(|s| matches!(s, Step::GatewayRuntime { .. }))
                    .count()
                    <= 1
            );
        }
    }
    let topology = Topology::parse(&fixture(true, ["all"; 4])).unwrap();
    let plan = ReviewablePlan::for_host(&topology, "all").unwrap();
    assert_eq!(plan.ssh_steps().count(), 0);
    assert!(
        plan.steps
            .iter()
            .any(|s| matches!(s, Step::AgentEndpoint { port: 8765, .. }))
    );
    assert!(ReviewablePlan::for_host(&topology, "missing").is_err());
}

#[test]
fn rejects_unknown_fields_invalid_syntax_ids_addresses_paths_roles_and_ports() {
    let valid = fixture(true, ["g", "c", "w", "b"]);
    for invalid in [
        valid.replacen("schema_version = 1", "schema_version = 2", 1),
        format!("secret_token = 'DO_NOT_ECHO'\n{valid}"),
        valid.replacen("uid = 1000", "uid = 1000\nexec = 'DO_NOT_ECHO'", 1),
        valid.replace(
            "roles = [\"gateway\"]",
            "roles = [\"gateway\", \"gateway\"]",
        ),
        valid.replace("roles = [\"gateway\"]", "roles = [\"compute\"]"),
        valid.replace("id = \"g\"", "id = \"bad/id\""),
        valid.replace("g.example.test", "-oProxyCommand=DO_NOT_ECHO"),
        valid.replace("g.example.test", "bad..name"),
        valid.replace("g.example.test", "999.999.999.999"),
        valid.replace("g.example.test", "0.0.0.0"),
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
        assert_eq!(
            error.to_string(),
            "invalid topology: check schema, hosts, routes and limits"
        );
        assert!(!format!("{error:?}").contains("DO_NOT_ECHO"));
    }
}

#[test]
fn all_role_placements_are_supported_and_never_plan_a_self_tunnel() {
    let names = ["a", "b", "c", "d"];
    for g in names {
        for c in names {
            for w in names {
                for b in names {
                    let topology = Topology::parse(&fixture(true, [g, c, w, b])).unwrap();
                    for host in topology.hosts() {
                        let plan = ReviewablePlan::for_host(&topology, host.id.as_str()).unwrap();
                        assert!(
                            plan.ssh_steps()
                                .all(|s| s.initiator == host.id && s.target != host.id)
                        );
                        assert!(plan.restrictions.iter().all(|r| r.host == host.id));
                        for step in &plan.steps {
                            match step {
                                Step::GatewayRuntime { bind, .. }
                                | Step::AgentEndpoint { bind, .. } => assert!(bind.is_loopback()),
                                Step::Ssh(ssh) => assert!(
                                    ssh.forwards.iter().all(|f| f.listen_address.is_loopback()
                                        && f.destination_address.is_loopback())
                                ),
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn required_accesses_are_explicit_and_interactive_keys_are_separate() {
    let valid = fixture(true, ["g", "c", "w", "b"]);
    for field in [
        "machine_access = \"machine\"\n",
        "gateway_access = \"reverse\"\n",
        "engineer_access = \"engineer\"\n",
        "jump_access = \"jump\"\n",
    ] {
        assert!(Topology::parse(&valid.replace(field, "")).is_err());
    }
    assert!(
        Topology::parse(&valid.replace("/home/dutkit/.ssh/engineer", "/home/dutkit/.ssh/jump"))
            .is_err()
    );
    let lan = fixture(false, ["g", "c", "w", "b"]);
    let topology = Topology::parse(&lan).unwrap();
    let gateway = ReviewablePlan::for_host(&topology, "g").unwrap();
    let profile = &gateway.restrictions[0];
    assert_eq!(profile.permit_open, ["127.0.0.1:8765"]);
    assert!(profile.permit_listen.is_empty());
    assert_eq!(profile.allow_tcp_forwarding(), "local");
}

#[test]
fn duplicate_routes_hosts_and_cross_route_actual_host_listener_conflicts_fail() {
    let valid = fixture(true, ["g", "c", "w", "b"]);
    let route = valid.split("[[routes]]").nth(1).unwrap();
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{route}")).is_err());
    let second = route.replace("id = \"lab\"", "id = \"other\"");
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{second}")).is_err());
    assert!(Topology::parse(&valid.replace("id = \"c\"", "id = \"g\"")).is_err());
    assert!(Topology::parse(&valid.replace("id = \"jump\"", "id = \"machine\"")).is_err());
    let distinct = second
        .replace("mcp_port = 8765", "mcp_port = 8766")
        .replace("agent_port = 18765", "agent_port = 18766")
        .replace("bastion_mcp_port = 28765", "bastion_mcp_port = 28766");
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{distinct}")).is_err());
    let distinct = distinct.replace("bastion_ssh_port = 2222", "bastion_ssh_port = 2223");
    assert!(Topology::parse(&format!("{valid}\n[[routes]]{distinct}")).is_ok());
    assert!(
        Topology::parse(&valid.replace("bastion_ssh_port = 2222", "bastion_ssh_port = 22"))
            .is_err()
    );
    assert!(Topology::parse(&valid.replace("initiator = \"c\"", "initiator = \"w\"")).is_err());
}

#[test]
fn proposed_example_parses_without_reading_referenced_local_files() {
    let topology = Topology::parse(include_str!("../../../config/topology.example.toml")).unwrap();
    ReviewablePlan::for_host(&topology, "compute").unwrap();
}

#[test]
fn fully_local_plan_needs_no_ssh_access_and_parser_limit_is_inclusive() {
    let fixture = fixture(true, ["all"; 4]);
    let (hosts, rest) = fixture.split_once("[[ssh_access]]").unwrap();
    let (_, route) = rest.split_once("[[routes]]").unwrap();
    let route = route
        .lines()
        .filter(|line| !line.contains("_access ="))
        .collect::<Vec<_>>()
        .join("\n");
    let local = format!(
        "{}\n[[routes]]\n{route}\n",
        hosts.replace("schema_version = 1", "schema_version = 1\nssh_access = []")
    );
    let mut padded = local.clone();
    padded.push('#');
    padded.push_str(&"x".repeat(1_048_576 - padded.len()));
    let topology = Topology::parse(&padded).unwrap();
    assert_eq!(
        ReviewablePlan::for_host(&topology, "all")
            .unwrap()
            .ssh_steps()
            .count(),
        0
    );
    padded.push('x');
    assert!(Topology::parse(&padded).is_err());
}

#[test]
fn review_templates_are_host_scoped_hardened_and_never_install_interactive_ssh() {
    let topology = Topology::parse(&fixture(true, ["g", "c", "w", "b"])).unwrap();
    let compute = ReviewablePlan::for_host(&topology, "c").unwrap();
    assert_eq!(compute.files.len(), 1);
    let unit = &compute.files[0];
    assert_eq!(unit.path, "systemd/dutkit-lab-machine.service");
    for required in [
        "User=dutkit",
        "ExecStart=/usr/bin/ssh",
        "Restart=on-failure",
        "StrictHostKeyChecking=yes",
        "127.0.0.1:2222:127.0.0.1:22",
        "127.0.0.1:18765:127.0.0.1:28765",
    ] {
        assert!(unit.contents.contains(required), "missing {required}");
    }
    assert!(!unit.contents.contains("User=root"));
    assert!(!unit.contents.contains("ProxyCommand"));
    assert!(
        ReviewablePlan::for_host(&topology, "w")
            .unwrap()
            .files
            .is_empty()
    );
    let bastion = ReviewablePlan::for_host(&topology, "b").unwrap();
    assert_eq!(bastion.files.len(), 3);
    for file in &bastion.files {
        assert!(file.path.starts_with("sshd/"));
        for required in [
            "MaxSessions 0",
            "ForceCommand /usr/bin/false",
            "PermitTTY no",
            "AllowAgentForwarding no",
            "X11Forwarding no",
            "PermitTunnel no",
            "GatewayPorts no",
            "AllowStreamLocalForwarding no",
        ] {
            assert!(file.contents.contains(required), "missing {required}");
        }
        assert!(file.contents.ends_with("Match all\n"));
        assert!(!file.contents.contains("0.0.0.0"));
        assert!(!file.contents.contains("PRIVATE KEY"));
        assert!(!file.contents.contains("/home/dutkit/.ssh/"));
    }
    let local = Topology::parse(&fixture(true, ["all"; 4])).unwrap();
    assert!(
        ReviewablePlan::for_host(&local, "all")
            .unwrap()
            .files
            .is_empty()
    );
}

#[test]
fn lan_machine_account_profile_has_an_exact_review_snapshot() {
    let topology = Topology::parse(&fixture(false, ["g", "c", "w", "b"])).unwrap();
    let gateway = ReviewablePlan::for_host(&topology, "g").unwrap();
    assert_eq!(gateway.files.len(), 1);
    assert_eq!(gateway.files[0].path, "sshd/dutkit-lab-machine.conf");
    assert_eq!(
        gateway.files[0].contents,
        "# Review only: merge and validate with existing sshd policy before any install.\nMatch User machine\n    AuthenticationMethods publickey\n    PasswordAuthentication no\n    KbdInteractiveAuthentication no\n    MaxSessions 0\n    ForceCommand /usr/bin/false\n    PermitTTY no\n    AllowAgentForwarding no\n    X11Forwarding no\n    PermitTunnel no\n    AllowStreamLocalForwarding no\n    GatewayPorts no\n    AllowTcpForwarding local\n    PermitOpen 127.0.0.1:8765\n    PermitListen none\nMatch all\n"
    );
    assert_eq!(
        gateway.restrictions[0].authorized_key_options,
        gateway.restrictions[0].authorized_key_options()
    );
}

#[test]
fn repeated_routes_have_unique_templates_and_never_merge_account_permissions() {
    let valid = fixture(false, ["g", "c", "w", "b"]);
    let route = valid.split("[[routes]]").nth(1).unwrap();
    let second = route
        .replace("id = \"lab\"", "id = \"other\"")
        .replace("mcp_port = 8765", "mcp_port = 8766")
        .replace("agent_port = 18765", "agent_port = 18766")
        .replace(
            "machine_access = \"machine\"",
            "machine_access = \"second\"",
        );
    let access = "\n[[ssh_access]]\nid = 'second'\ninitiator = 'c'\ntarget = 'g'\nuser = 'second'\nkey_file = '/home/dutkit/.ssh/second'\nknown_hosts_file = '/home/dutkit/.ssh/known_hosts'\n";
    let input = format!("{valid}{access}\n[[routes]]{second}");
    let topology = Topology::parse(&input).unwrap();
    let compute = ReviewablePlan::for_host(&topology, "c").unwrap();
    assert_eq!(compute.files.len(), 2);
    assert_ne!(compute.files[0].path, compute.files[1].path);
    let gateway = ReviewablePlan::for_host(&topology, "g").unwrap();
    assert_eq!(gateway.files.len(), 2);
    assert_ne!(gateway.files[0].path, gateway.files[1].path);
    let conflicting =
        Topology::parse(&input.replace("user = 'second'", "user = 'machine'")).unwrap();
    assert!(ReviewablePlan::for_host(&conflicting, "g").is_err());
    let long_ids = fixture(false, ["g", "c", "w", "b"])
        .replace("id = \"lab\"", &format!("id = \"{}\"", "r".repeat(128)))
        .replace("id = \"machine\"", &format!("id = \"{}\"", "a".repeat(128)))
        .replace(
            "machine_access = \"machine\"",
            &format!("machine_access = \"{}\"", "a".repeat(128)),
        );
    let topology = Topology::parse(&long_ids).unwrap();
    assert!(ReviewablePlan::for_host(&topology, "c").is_err());
}
