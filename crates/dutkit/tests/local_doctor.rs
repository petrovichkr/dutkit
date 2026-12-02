#[path = "../src/lifecycle_cli.rs"]
#[allow(dead_code)]
mod lifecycle_cli;

use clap::Parser;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    doctor: lifecycle_cli::DoctorArgs,
}

#[test]
fn local_diagnostics_require_explicit_opt_in_and_can_combine_with_gateway() {
    let default =
        Cli::try_parse_from(["test", "--topology", "unused", "--host", "compute"]).unwrap();
    assert!(!default.doctor.local);
    let explicit = Cli::try_parse_from([
        "test",
        "--topology",
        "unused",
        "--host",
        "compute",
        "--local",
        "--gateway",
    ])
    .unwrap();
    assert!(explicit.doctor.local);
    assert!(explicit.doctor.gateway);
}

#[test]
fn local_stage_exposes_an_async_plan_scoped_helper_without_running_it() {
    let _helper = lifecycle_cli::local_doctor::checks;
}
