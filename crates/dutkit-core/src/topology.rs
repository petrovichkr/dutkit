//! Pure topology parse/plans, plus explicit local draft creation. No executor.
use dutkit_protocol::Id;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt,
    net::{IpAddr, Ipv4Addr},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Gateway,
    Compute,
    Workstation,
    Bastion,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub id: Id,
    pub roles: Vec<Role>,
    pub ssh_address: String,
    pub ssh_port: u16,
    pub user: String,
    pub uid: u32,
}

/// Local key and known-host references belong to the initiator, not the target.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SshAccess {
    pub id: Id,
    pub initiator: Id,
    pub target: Id,
    pub user: String,
    pub key_file: String,
    pub known_hosts_file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteMode {
    Lan,
    Nat,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub id: Id,
    pub mode: RouteMode,
    pub gateway: Id,
    pub compute: Id,
    pub workstation: Id,
    pub bastion: Option<Id>,
    pub mcp_port: u16,
    pub agent_port: u16,
    pub bastion_mcp_port: Option<u16>,
    pub bastion_ssh_port: Option<u16>,
    pub machine_access: Option<Id>,
    pub gateway_access: Option<Id>,
    pub engineer_access: Option<Id>,
    pub jump_access: Option<Id>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTopology {
    schema_version: u32,
    hosts: Vec<Host>,
    ssh_access: Vec<SshAccess>,
    routes: Vec<Route>,
}

#[derive(Debug)]
pub struct Topology(RawTopology);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopologyError;

impl fmt::Display for TopologyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid topology: check schema, hosts, routes and limits")
    }
}
impl std::error::Error for TopologyError {}

impl Topology {
    pub fn parse(input: &str) -> Result<Self, TopologyError> {
        if input.len() > 1_048_576 {
            return Err(TopologyError);
        }
        let raw: RawTopology = toml::from_str(input).map_err(|_| TopologyError)?;
        let topology = Self(raw);
        topology.validate()?;
        Ok(topology)
    }

    pub fn hosts(&self) -> &[Host] {
        &self.0.hosts
    }

    pub fn routes(&self) -> &[Route] {
        &self.0.routes
    }

    fn host(&self, id: &Id) -> Result<&Host, TopologyError> {
        self.0
            .hosts
            .iter()
            .find(|h| &h.id == id)
            .ok_or(TopologyError)
    }

    fn access(&self, id: &Option<Id>, from: &Id, to: &Id) -> Result<&SshAccess, TopologyError> {
        let access = self
            .0
            .ssh_access
            .iter()
            .find(|a| Some(&a.id) == id.as_ref())
            .ok_or(TopologyError)?;
        if &access.initiator != from || &access.target != to {
            return Err(TopologyError);
        }
        Ok(access)
    }

    fn validate(&self) -> Result<(), TopologyError> {
        if self.0.schema_version != 1 || self.0.hosts.is_empty() || self.0.routes.is_empty() {
            return Err(TopologyError);
        }
        let mut ids = HashSet::new();
        let mut listeners = HashSet::new();
        for host in &self.0.hosts {
            let roles: HashSet<_> = host.roles.iter().collect();
            if !ids.insert(&host.id)
                || roles.is_empty()
                || roles.len() != host.roles.len()
                || !valid_address(&host.ssh_address)
                || !valid_user(&host.user)
                || host.ssh_port == 0
            {
                return Err(TopologyError);
            }
            listeners.insert((host.id.clone(), host.ssh_port));
        }
        ids.clear();
        for access in &self.0.ssh_access {
            self.host(&access.initiator)?;
            self.host(&access.target)?;
            if !ids.insert(&access.id)
                || !valid_user(&access.user)
                || !valid_path(&access.key_file)
                || !valid_path(&access.known_hosts_file)
            {
                return Err(TopologyError);
            }
        }
        ids.clear();
        for route in &self.0.routes {
            if !ids.insert(&route.id)
                || route.mcp_port == 0
                || route.agent_port == 0
                || route.bastion_mcp_port == Some(0)
                || route.bastion_ssh_port == Some(0)
            {
                return Err(TopologyError);
            }
            for (id, role) in [
                (&route.gateway, Role::Gateway),
                (&route.compute, Role::Compute),
                (&route.workstation, Role::Workstation),
            ] {
                if !self.host(id)?.roles.contains(&role) {
                    return Err(TopologyError);
                }
            }
            if route.mode == RouteMode::Nat {
                let bastion = route.bastion.as_ref().ok_or(TopologyError)?;
                if !self.host(bastion)?.roles.contains(&Role::Bastion)
                    || route.bastion_mcp_port.is_none()
                    || route.bastion_ssh_port.is_none()
                {
                    return Err(TopologyError);
                }
            } else if route.bastion.is_some()
                || route.bastion_mcp_port.is_some()
                || route.bastion_ssh_port.is_some()
                || route.gateway_access.is_some()
                || route.jump_access.is_some()
            {
                return Err(TopologyError);
            }
            // Validate even supplied but unused references; no silently dangling identities.
            let b = route.bastion.as_ref().unwrap_or(&route.gateway);
            for (access, from, to) in [
                (
                    &route.machine_access,
                    &route.compute,
                    if route.mode == RouteMode::Lan {
                        &route.gateway
                    } else {
                        b
                    },
                ),
                (&route.gateway_access, &route.gateway, b),
                (&route.engineer_access, &route.workstation, &route.compute),
                (&route.jump_access, &route.workstation, b),
            ] {
                if access.is_some() {
                    self.access(access, from, to)?;
                }
            }
            reserve(&mut listeners, &route.gateway, route.mcp_port)?;
            let (steps, _) = self.route_plan(route)?;
            for step in steps {
                if let Step::Ssh(ssh) = step {
                    for forward in ssh.forwards {
                        let host = match forward.direction {
                            ForwardDirection::Local => &ssh.initiator,
                            ForwardDirection::Remote => &ssh.target,
                        };
                        reserve(&mut listeners, host, forward.listen_port)?;
                    }
                }
            }
        }
        // Interactive compute access must never reuse a forwarding-only account/key.
        for route in &self.0.routes {
            if let Some(engineer) = &route.engineer_access {
                let access = self
                    .0
                    .ssh_access
                    .iter()
                    .find(|a| &a.id == engineer)
                    .ok_or(TopologyError)?;
                for other in self
                    .0
                    .routes
                    .iter()
                    .flat_map(|r| [&r.machine_access, &r.gateway_access, &r.jump_access])
                    .flatten()
                {
                    let machine = self
                        .0
                        .ssh_access
                        .iter()
                        .find(|a| &a.id == other)
                        .ok_or(TopologyError)?;
                    if (access.target == machine.target && access.user == machine.user)
                        || (access.initiator == machine.initiator
                            && access.key_file == machine.key_file)
                    {
                        return Err(TopologyError);
                    }
                }
            }
        }
        Ok(())
    }

    fn route_plan(
        &self,
        r: &Route,
    ) -> Result<(Vec<Step>, Vec<ForwardingRestriction>), TopologyError> {
        let mut steps = Vec::new();
        let mut restrictions = Vec::new();
        let g = self.host(&r.gateway)?;
        let c = self.host(&r.compute)?;
        let w = self.host(&r.workstation)?;
        let mut endpoint = r.mcp_port;
        if r.mode == RouteMode::Lan {
            if g.id != c.id {
                let ssh = self.ssh(
                    r,
                    c,
                    g,
                    &r.machine_access,
                    vec![Forward::local(r.agent_port, r.mcp_port)],
                )?;
                restrictions.push(ForwardingRestriction::from_ssh(&ssh));
                steps.push(Step::Ssh(Box::new(ssh)));
                endpoint = r.agent_port;
            }
            if w.id != c.id {
                steps.push(Step::Ssh(Box::new(self.interactive(
                    r,
                    w,
                    c,
                    &c.ssh_address,
                    c.ssh_port,
                )?)));
            }
        } else {
            let b = self.host(r.bastion.as_ref().ok_or(TopologyError)?)?;
            let reverse_mcp = r.bastion_mcp_port.ok_or(TopologyError)?;
            let reverse_ssh = r.bastion_ssh_port.ok_or(TopologyError)?;
            let mut compute_forwards = Vec::new();
            if g.id != c.id {
                let source = if g.id == b.id {
                    r.mcp_port
                } else {
                    reverse_mcp
                };
                if g.id != b.id {
                    let ssh = self.ssh(
                        r,
                        g,
                        b,
                        &r.gateway_access,
                        vec![Forward::remote(reverse_mcp, r.mcp_port)],
                    )?;
                    restrictions.push(ForwardingRestriction::from_ssh(&ssh));
                    steps.push(Step::Ssh(Box::new(ssh)));
                }
                if c.id != b.id {
                    compute_forwards.push(Forward::local(r.agent_port, source));
                    endpoint = r.agent_port;
                } else {
                    endpoint = source;
                }
            }
            if c.id != w.id && c.id != b.id {
                compute_forwards.push(Forward::remote(reverse_ssh, c.ssh_port));
            }
            if !compute_forwards.is_empty() {
                let ssh = self.ssh(r, c, b, &r.machine_access, compute_forwards)?;
                restrictions.push(ForwardingRestriction::from_ssh(&ssh));
                steps.push(Step::Ssh(Box::new(ssh)));
            }
            if w.id != c.id {
                let direct = c.id == b.id;
                let mut ssh = self.interactive(
                    r,
                    w,
                    c,
                    if direct { &c.ssh_address } else { "127.0.0.1" },
                    if direct { c.ssh_port } else { reverse_ssh },
                )?;
                if !direct && w.id != b.id {
                    let access = self.access(&r.jump_access, &w.id, &b.id)?;
                    let mut arguments = base_arguments(b, access, b.ssh_port);
                    arguments.extend([
                        "-W".into(),
                        format!("127.0.0.1:{reverse_ssh}"),
                        format!("{}@{}", access.user, b.ssh_address),
                    ]);
                    let jump = Jump {
                        target: b.id.clone(),
                        access: access.clone(),
                        arguments,
                    };
                    restrictions.push(ForwardingRestriction {
                        host: b.id.clone(),
                        access: access.id.clone(),
                        user: access.user.clone(),
                        permit_open: vec![format!("127.0.0.1:{reverse_ssh}")],
                        permit_listen: Vec::new(),
                        deny_shell_exec_subsystems: true,
                        gateway_ports_no: true,
                        max_sessions: 0,
                        permit_tty: false,
                        allow_agent_forwarding: false,
                        x11_forwarding: false,
                        permit_tunnel: false,
                        authorized_key_options: Vec::new(),
                    });
                    ssh.jump = Some(jump);
                }
                steps.push(Step::Ssh(Box::new(ssh)));
            }
        }
        steps.push(Step::AgentEndpoint {
            host: c.id.clone(),
            route: r.id.clone(),
            bind: Ipv4Addr::LOCALHOST,
            port: endpoint,
        });
        Ok((steps, restrictions))
    }

    fn ssh(
        &self,
        route: &Route,
        from: &Host,
        to: &Host,
        access: &Option<Id>,
        forwards: Vec<Forward>,
    ) -> Result<SshStep, TopologyError> {
        let access = self.access(access, &from.id, &to.id)?.clone();
        let mut arguments = base_arguments(to, &access, to.ssh_port);
        arguments.extend([
            "-N".into(),
            "-T".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
        ]);
        for forward in &forwards {
            arguments.push(
                match forward.direction {
                    ForwardDirection::Local => "-L",
                    ForwardDirection::Remote => "-R",
                }
                .into(),
            );
            arguments.push(format!(
                "127.0.0.1:{}:127.0.0.1:{}",
                forward.listen_port, forward.destination_port
            ));
        }
        arguments.push(format!("{}@{}", access.user, to.ssh_address));
        Ok(SshStep {
            route: route.id.clone(),
            initiator: from.id.clone(),
            target: to.id.clone(),
            access,
            forwards,
            arguments,
            jump: None,
            interactive: false,
        })
    }

    fn interactive(
        &self,
        route: &Route,
        from: &Host,
        to: &Host,
        address: &str,
        port: u16,
    ) -> Result<SshStep, TopologyError> {
        let access = self
            .access(&route.engineer_access, &from.id, &to.id)?
            .clone();
        let mut arguments = base_arguments(to, &access, port);
        arguments.push(format!("{}@{address}", access.user));
        Ok(SshStep {
            route: route.id.clone(),
            initiator: from.id.clone(),
            target: to.id.clone(),
            access,
            forwards: Vec::new(),
            arguments,
            jump: None,
            interactive: true,
        })
    }
}

fn reserve(listeners: &mut HashSet<(Id, u16)>, host: &Id, port: u16) -> Result<(), TopologyError> {
    if port == 0 || !listeners.insert((host.clone(), port)) {
        return Err(TopologyError);
    }
    Ok(())
}

fn valid_user(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b == b'_' || (i > 0 && (b.is_ascii_digit() || b == b'-'))
        })
}

fn valid_address(s: &str) -> bool {
    if let Ok(ip) = s.parse::<IpAddr>() {
        return !ip.is_unspecified() && !ip.is_multicast();
    }
    !s.is_empty()
        && s.len() <= 253
        && !s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn valid_path(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 4096
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
        && s.len() > 1
        && !s[1..]
            .split('/')
            .any(|p| p == "." || p == ".." || p.is_empty())
}

fn base_arguments(host: &Host, access: &SshAccess, port: u16) -> Vec<String> {
    vec![
        "-F".into(),
        "/dev/null".into(),
        "-p".into(),
        port.to_string(),
        "-i".into(),
        access.key_file.clone(),
        "-o".into(),
        format!("UserKnownHostsFile={}", access.known_hosts_file),
        "-o".into(),
        "GlobalKnownHostsFile=/dev/null".into(),
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
        "-o".into(),
        format!("HostKeyAlias={}", host.ssh_address),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "IdentityAgent=none".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ForwardAgent=no".into(),
        "-o".into(),
        "ForwardX11=no".into(),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardDirection {
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Forward {
    pub direction: ForwardDirection,
    pub listen_address: Ipv4Addr,
    pub listen_port: u16,
    pub destination_address: Ipv4Addr,
    pub destination_port: u16,
}
impl Forward {
    fn local(listen_port: u16, destination_port: u16) -> Self {
        Self {
            direction: ForwardDirection::Local,
            listen_address: Ipv4Addr::LOCALHOST,
            listen_port,
            destination_address: Ipv4Addr::LOCALHOST,
            destination_port,
        }
    }
    fn remote(listen_port: u16, destination_port: u16) -> Self {
        Self {
            direction: ForwardDirection::Remote,
            listen_address: Ipv4Addr::LOCALHOST,
            listen_port,
            destination_address: Ipv4Addr::LOCALHOST,
            destination_port,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Jump {
    pub target: Id,
    pub access: SshAccess,
    /// SSH stdio forwarding argv, NOT a joined ProxyCommand shell string.
    pub arguments: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SshStep {
    pub route: Id,
    pub initiator: Id,
    pub target: Id,
    pub access: SshAccess,
    pub forwards: Vec<Forward>,
    /// Arguments excluding executable; a jump needs separate typed stdio wiring.
    pub arguments: Vec<String>,
    pub jump: Option<Jump>,
    pub interactive: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    GatewayRuntime {
        bind: Ipv4Addr,
        ports: Vec<u16>,
    },
    AgentEndpoint {
        host: Id,
        route: Id,
        bind: Ipv4Addr,
        port: u16,
    },
    Ssh(Box<SshStep>),
}

/// Recommendations, not installed or verified sshd/authorized_keys configuration.
#[derive(Debug, Clone, Serialize)]
pub struct ForwardingRestriction {
    pub host: Id,
    pub access: Id,
    pub user: String,
    pub permit_open: Vec<String>,
    pub permit_listen: Vec<String>,
    pub deny_shell_exec_subsystems: bool,
    pub gateway_ports_no: bool,
    pub max_sessions: u32,
    pub permit_tty: bool,
    pub allow_agent_forwarding: bool,
    pub x11_forwarding: bool,
    pub permit_tunnel: bool,
    /// Options only; public keys are deliberately absent from topology/plans.
    pub authorized_key_options: Vec<String>,
}
impl ForwardingRestriction {
    /// Options only, never key material. Empty permit lists require sshd `none`.
    /// MaxSessions=0 and the other account restrictions remain mandatory.
    pub fn authorized_key_options(&self) -> Vec<String> {
        let mut options = vec!["restrict".to_owned(), "port-forwarding".to_owned()];
        options.extend(
            self.permit_open
                .iter()
                .map(|p| format!("permitopen=\"{p}\"")),
        );
        options.extend(
            self.permit_listen
                .iter()
                .map(|p| format!("permitlisten=\"{p}\"")),
        );
        options
    }

    /// Exact sshd AllowTcpForwarding recommendation, inferred from approved legs.
    pub fn allow_tcp_forwarding(&self) -> &'static str {
        match (self.permit_open.is_empty(), self.permit_listen.is_empty()) {
            (false, true) => "local",
            (true, false) => "remote",
            (false, false) => "yes",
            (true, true) => "no",
        }
    }

    fn from_ssh(ssh: &SshStep) -> Self {
        let mut result = Self {
            host: ssh.target.clone(),
            access: ssh.access.id.clone(),
            user: ssh.access.user.clone(),
            permit_open: Vec::new(),
            permit_listen: Vec::new(),
            deny_shell_exec_subsystems: true,
            gateway_ports_no: true,
            max_sessions: 0,
            permit_tty: false,
            allow_agent_forwarding: false,
            x11_forwarding: false,
            permit_tunnel: false,
            authorized_key_options: Vec::new(),
        };
        for f in &ssh.forwards {
            match f.direction {
                ForwardDirection::Local => result
                    .permit_open
                    .push(format!("127.0.0.1:{}", f.destination_port)),
                ForwardDirection::Remote => result
                    .permit_listen
                    .push(format!("127.0.0.1:{}", f.listen_port)),
            }
        }
        result
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PlannedFile {
    pub path: String,
    pub contents: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageCheck {
    pub package: String,
    /// Declared dependency only: no package manager or OS probe has run.
    pub status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewablePlan {
    pub host: Id,
    pub roles: Vec<Role>,
    pub target_os: &'static str,
    pub steps: Vec<Step>,
    pub routes: Vec<Route>,
    pub files: Vec<PlannedFile>,
    pub required_packages: Vec<String>,
    pub package_checks: Vec<PackageCheck>,
    pub restrictions: Vec<ForwardingRestriction>,
}

impl ReviewablePlan {
    /// Selects one explicit host. No reads, network, execution or remote mutation.
    pub fn for_host(topology: &Topology, host: &str) -> Result<Self, TopologyError> {
        let id = Id::try_from(host.to_owned()).map_err(|_| TopologyError)?;
        let host = topology.host(&id)?;
        let mut plan = Self {
            host: id.clone(),
            roles: host.roles.clone(),
            target_os: "debian13",
            steps: Vec::new(),
            routes: Vec::new(),
            files: Vec::new(),
            required_packages: Vec::new(),
            package_checks: Vec::new(),
            restrictions: Vec::new(),
        };
        let mut ports = Vec::new();
        for route in &topology.0.routes {
            if [&route.gateway, &route.compute, &route.workstation].contains(&&id)
                || route.bastion.as_ref() == Some(&id)
            {
                plan.routes.push(route.clone());
            }
            if route.gateway == id {
                ports.push(route.mcp_port);
            }
            let (steps, restrictions) = topology.route_plan(route)?;
            plan.steps.extend(steps.into_iter().filter(|s| match s {
                Step::Ssh(s) => s.initiator == id,
                Step::AgentEndpoint { host, .. } => host == &id,
                Step::GatewayRuntime { .. } => false,
            }));
            plan.restrictions
                .extend(restrictions.into_iter().filter(|r| r.host == id));
        }
        if host.roles.contains(&Role::Gateway) {
            plan.steps.insert(
                0,
                Step::GatewayRuntime {
                    bind: Ipv4Addr::LOCALHOST,
                    ports,
                },
            );
        }
        if plan.ssh_steps().next().is_some()
            || host.roles.contains(&Role::Workstation)
            || host.roles.contains(&Role::Compute)
        {
            plan.required_packages.push("openssh-client".into());
        }
        if host
            .roles
            .iter()
            .any(|r| matches!(r, Role::Gateway | Role::Compute | Role::Bastion))
        {
            plan.required_packages.push("openssh-server".into());
        }
        if host.roles.contains(&Role::Compute) {
            plan.required_packages.push("tmux".into());
        }
        for restriction in &mut plan.restrictions {
            restriction.authorized_key_options = restriction.authorized_key_options();
        }
        plan.files = plan.render_files(host)?;
        if plan
            .files
            .iter()
            .any(|file| file.path.starts_with("systemd/"))
        {
            plan.required_packages.push("systemd".into());
        }
        plan.package_checks = plan
            .required_packages
            .iter()
            .map(|package| PackageCheck {
                package: package.clone(),
                status: "not_checked",
            })
            .collect();
        Ok(plan)
    }

    fn render_files(&self, host: &Host) -> Result<Vec<PlannedFile>, TopologyError> {
        let mut files = Vec::new();
        for ssh in self
            .ssh_steps()
            .filter(|s| !s.interactive && s.jump.is_none())
        {
            if files.len() >= 64 {
                return Err(TopologyError);
            }
            let arguments = ssh
                .arguments
                .iter()
                .map(|s| systemd_argument(s))
                .collect::<Result<Vec<_>, _>>()?
                .join(" ");
            files.push(PlannedFile {
                path: format!("systemd/dutkit-{}-{}.service", ssh.route.as_str(), ssh.access.id.as_str()),
                contents: format!("# Review only: not installed or verified on target systemd.\n[Unit]\nDescription=DutKit SSH transport\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nType=simple\nUser={}\nExecStart=/usr/bin/ssh {arguments}\nRestart=on-failure\nRestartSec=5s\nNoNewPrivileges=yes\nPrivateTmp=yes\nProtectSystem=strict\nProtectHome=read-only\n\n[Install]\nWantedBy=multi-user.target\n", host.user),
            });
        }
        // A Match User drop-in cannot impose two inconsistent account policies.
        // Refuse rather than rely on Include order or accidentally broaden rights.
        for (index, restriction) in self.restrictions.iter().enumerate() {
            if files.len() >= 64 {
                return Err(TopologyError);
            }
            if self.restrictions[..index]
                .iter()
                .any(|r| r.user == restriction.user)
            {
                return Err(TopologyError);
            }
            let route = self
                .routes
                .iter()
                .find(|r| {
                    [&r.machine_access, &r.gateway_access, &r.jump_access]
                        .into_iter()
                        .any(|id| id.as_ref() == Some(&restriction.access))
                })
                .ok_or(TopologyError)?;
            let open = if restriction.permit_open.is_empty() {
                "none".to_owned()
            } else {
                restriction.permit_open.join(" ")
            };
            let listen = if restriction.permit_listen.is_empty() {
                "none".to_owned()
            } else {
                restriction.permit_listen.join(" ")
            };
            files.push(PlannedFile {
                path: format!("sshd/dutkit-{}-{}.conf", route.id.as_str(), restriction.access.as_str()),
                contents: format!("# Review only: merge and validate with existing sshd policy before any install.\nMatch User {}\n    AuthenticationMethods publickey\n    PasswordAuthentication no\n    KbdInteractiveAuthentication no\n    MaxSessions 0\n    ForceCommand /usr/bin/false\n    PermitTTY no\n    AllowAgentForwarding no\n    X11Forwarding no\n    PermitTunnel no\n    AllowStreamLocalForwarding no\n    GatewayPorts no\n    AllowTcpForwarding {}\n    PermitOpen {open}\n    PermitListen {listen}\nMatch all\n", restriction.user, restriction.allow_tcp_forwarding()),
            });
        }
        let mut paths = HashSet::new();
        if files.len() > 64
            || files.iter().any(|file| {
                file.contents.len() > 65_536
                    || file.path.split('/').any(|component| component.len() > 255)
                    || !paths.insert(&file.path)
            })
            || files.iter().map(|file| file.contents.len()).sum::<usize>() > 1_048_576
        {
            return Err(TopologyError);
        }
        Ok(files)
    }

    pub fn ssh_steps(&self) -> impl Iterator<Item = &SshStep> {
        self.steps.iter().filter_map(|s| {
            if let Step::Ssh(ssh) = s {
                Some(ssh.as_ref())
            } else {
                None
            }
        })
    }
}

/// Quote one systemd ExecStart argument, not a shell word. No shell is invoked.
fn systemd_argument(argument: &str) -> Result<String, TopologyError> {
    if argument.chars().any(char::is_control) {
        return Err(TopologyError);
    }
    let escaped = argument
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    Ok(format!("\"{escaped}\""))
}

/// Exclusively create the compiled example as a private local draft. This is
/// separate from parse/planning and never writes any managed infrastructure file.
pub fn create_local_topology_draft(path: &std::path::Path) -> Result<(), TopologyError> {
    #[cfg(target_os = "linux")]
    {
        use rustix::{
            fs::{Mode, OFlags, fstat, open, openat},
            process::geteuid,
        };
        use std::{
            fs::File,
            io::Write,
            os::unix::{ffi::OsStrExt, fs::MetadataExt},
            path::Component,
        };
        if path
            .as_os_str()
            .as_bytes()
            .split(|b| *b == b'/')
            .any(|part| part == b"." || part == b"..")
        {
            return Err(TopologyError);
        }
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()
                .map_err(|_| TopologyError)?
                .join(path)
        };
        if absolute
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(TopologyError);
        }
        let name = absolute.file_name().ok_or(TopologyError)?;
        let parent = absolute.parent().ok_or(TopologyError)?;
        let uid = geteuid().as_raw();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut directory = open("/", flags, Mode::empty()).map_err(|_| TopologyError)?;
        // Check root as well as each descriptor-walked ancestor.
        for component in parent.components() {
            if let Component::Normal(name) = component {
                directory =
                    openat(&directory, name, flags, Mode::empty()).map_err(|_| TopologyError)?;
            }
            let stat = fstat(&directory).map_err(|_| TopologyError)?;
            if (stat.st_uid != 0 && stat.st_uid != uid)
                || (stat.st_mode & 0o022 != 0 && !(stat.st_uid == 0 && stat.st_mode & 0o1000 != 0))
            {
                return Err(TopologyError);
            }
        }
        let stat = fstat(&directory).map_err(|_| TopologyError)?;
        if stat.st_uid != uid || stat.st_mode & 0o022 != 0 {
            return Err(TopologyError);
        }
        let fd = openat(
            &directory,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| TopologyError)?;
        let mut file = File::from(fd);
        let metadata = file.metadata().map_err(|_| TopologyError)?;
        if !metadata.is_file()
            || metadata.uid() != uid
            || metadata.nlink() != 1
            || metadata.mode() & 0o7777 != 0o600
        {
            return Err(TopologyError);
        }
        file.write_all(include_bytes!("../../../config/topology.example.toml"))
            .map_err(|_| TopologyError)?;
        file.sync_all().map_err(|_| TopologyError)?;
        File::from(directory)
            .sync_all()
            .map_err(|_| TopologyError)?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        Err(TopologyError)
    }
}

#[cfg(test)]
mod template_tests {
    use super::systemd_argument;

    #[test]
    fn systemd_arguments_escape_metacharacters_without_a_shell() {
        assert_eq!(
            systemd_argument("a b\"c\\d%h$USER").unwrap(),
            "\"a b\\\"c\\\\d%%h$$USER\""
        );
        assert!(systemd_argument("x\nExecStart=unsafe").is_err());
        assert!(systemd_argument("x\0y").is_err());
    }
}
