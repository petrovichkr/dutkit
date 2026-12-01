use dutkit_core::{
    config::Config,
    resources::DeviceCatalog,
    storage::{
        AuditAction, Completion, JobState, JournalContext, JournalError, LocalOperatorConfirmation,
        MockStopEvidence, MockStopOutcome, ReconciliationPlan, SafetyJournal,
    },
};
use dutkit_protocol::{ErrorCode, Id};
use std::path::PathBuf;
use tempfile::TempDir;

fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.yaml")).unwrap(),
    )
}

fn context(principal: &str) -> JournalContext {
    JournalContext::new(
        Id::try_from(principal.to_owned()).unwrap(),
        Id::try_from(format!("approval-{principal}")).unwrap(),
    )
}

fn database() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    let path = dir.path().join("runtime.sqlite");
    (dir, path)
}

fn uncertain(journal: &mut SafetyJournal, device: &str) -> Id {
    let ctx = context("alice");
    let job = journal.record_queued(&ctx, device).unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    journal
        .record_finished(&ctx, job.id.as_str(), Completion::Uncertain)
        .unwrap();
    job.id
}

fn apply(journal: &mut SafetyJournal, plan: &ReconciliationPlan) -> Result<(), JournalError> {
    journal
        .apply_reconciliation(
            plan,
            LocalOperatorConfirmation::confirm(plan, context("operator")),
            MockStopEvidence::from_local_mock_stop(plan, MockStopOutcome::ConfirmedStopped)
                .unwrap(),
        )
        .map(|_| ())
}

#[test]
fn explicit_local_recovery_is_durable_audited_and_preserves_unknown_history() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job_id = uncertain(&mut journal, "bench-uart-01");
    let plan = journal.plan_reconciliation("bench-board-01").unwrap();
    let before = journal.audit_events().unwrap().len();
    apply(&mut journal, &plan).unwrap();
    assert!(journal.blocked_group("bench-board-01").unwrap().is_none());
    let events = journal.audit_events().unwrap();
    assert_eq!(events.len(), before + 1);
    let event = events.last().unwrap();
    assert_eq!(event.action, AuditAction::Recovered);
    assert_eq!(event.result, JobState::OutcomeUnknown);
    assert_eq!(event.principal_id.as_ref().unwrap().as_str(), "operator");
    assert_eq!(
        event.request_id.as_ref().unwrap().as_str(),
        "approval-operator"
    );
    assert_eq!(event.group_id, plan.block().group_id);
    assert_eq!(event.job_id, job_id);
    drop(journal);

    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert!(journal.blocked_group("bench-board-01").unwrap().is_none());
    assert_eq!(journal.audit_events().unwrap(), events);
    assert_eq!(
        journal
            .job(&context("alice"), job_id.as_str())
            .unwrap()
            .state,
        JobState::OutcomeUnknown
    );
    assert!(
        journal
            .record_queued(&context("alice"), "bench-probe-01")
            .is_ok()
    );
}

#[test]
fn absent_blocks_and_unknown_groups_do_not_produce_plans() {
    let (_dir, path) = database();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    for group in ["bench-board-01", "missing"] {
        assert!(matches!(
            journal.plan_reconciliation(group),
            Err(JournalError::Domain(ErrorCode::NotFound))
        ));
    }
}

#[test]
fn old_revision_cannot_remove_a_new_block_or_replay_a_recovery() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let first_job = uncertain(&mut journal, "bench-uart-01");
    let old = journal.plan_reconciliation("bench-board-01").unwrap();
    apply(&mut journal, &old).unwrap();
    let events = journal.audit_events().unwrap();
    assert_eq!(
        apply(&mut journal, &old),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(journal.audit_events().unwrap(), events);
    let second_job = uncertain(&mut journal, "bench-probe-01");
    let new = journal.plan_reconciliation("bench-board-01").unwrap();
    assert!(new.block().revision > old.block().revision);
    let events = journal.audit_events().unwrap();
    assert_eq!(
        apply(&mut journal, &old),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(
        journal.blocked_group("bench-board-01").unwrap().as_ref(),
        Some(new.block())
    );
    assert_eq!(journal.audit_events().unwrap(), events);
    apply(&mut journal, &new).unwrap();
    for job in [first_job, second_job] {
        assert_eq!(
            journal.job(&context("alice"), job.as_str()).unwrap().state,
            JobState::OutcomeUnknown
        );
    }
}

#[test]
fn active_job_in_independent_group_does_not_prevent_local_recovery() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    uncertain(&mut journal, "bench-uart-01");
    let active = journal
        .record_queued(&context("alice"), "bench-usb-01")
        .unwrap();
    let plan = journal.plan_reconciliation("bench-board-01").unwrap();
    apply(&mut journal, &plan).unwrap();
    assert_eq!(
        journal
            .job(&context("alice"), active.id.as_str())
            .unwrap()
            .state,
        JobState::Queued
    );
}

#[test]
fn restart_requires_fresh_plan_confirmation_and_evidence() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal
        .record_queued(&context("alice"), "bench-uart-01")
        .unwrap();
    drop(journal);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    let old = journal.plan_reconciliation("bench-board-01").unwrap();
    assert_eq!(
        journal
            .job(&context("alice"), job.id.as_str())
            .unwrap()
            .state,
        JobState::OutcomeUnknown
    );
    drop(journal);
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let fresh = journal.plan_reconciliation("bench-board-01").unwrap();
    assert_eq!(fresh.block(), old.block());
    assert!(fresh.epoch() > old.epoch());
    assert_eq!(
        apply(&mut journal, &old),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(
        journal.apply_reconciliation(
            &fresh,
            LocalOperatorConfirmation::confirm(&old, context("operator")),
            MockStopEvidence::from_local_mock_stop(&fresh, MockStopOutcome::ConfirmedStopped)
                .unwrap(),
        ),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    apply(&mut journal, &fresh).unwrap();
}

#[test]
fn failed_or_uncertain_stop_cannot_supply_evidence_or_modify_storage() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    uncertain(&mut journal, "bench-uart-01");
    let plan = journal.plan_reconciliation("bench-board-01").unwrap();
    let events = journal.audit_events().unwrap();
    for outcome in [MockStopOutcome::Failed, MockStopOutcome::Uncertain] {
        assert!(matches!(
            MockStopEvidence::from_local_mock_stop(&plan, outcome),
            Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
        ));
    }
    assert_eq!(journal.audit_events().unwrap(), events);
    assert_eq!(
        journal.blocked_group("bench-board-01").unwrap().as_ref(),
        Some(plan.block())
    );
}

#[test]
fn evidence_for_another_group_is_rejected() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    uncertain(&mut journal, "bench-uart-01");
    uncertain(&mut journal, "bench-usb-01");
    let board = journal.plan_reconciliation("bench-board-01").unwrap();
    let usb_group = catalog().device("bench-usb-01").unwrap().group_id().clone();
    let usb = journal.plan_reconciliation(usb_group.as_str()).unwrap();
    let events = journal.audit_events().unwrap();
    assert_eq!(
        journal.apply_reconciliation(
            &board,
            LocalOperatorConfirmation::confirm(&board, context("operator")),
            MockStopEvidence::from_local_mock_stop(&usb, MockStopOutcome::ConfirmedStopped)
                .unwrap(),
        ),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(journal.audit_events().unwrap(), events);
    assert_eq!(
        journal.blocked_group("bench-board-01").unwrap().as_ref(),
        Some(board.block())
    );
}

#[test]
fn plans_cannot_be_transferred_between_databases_with_matching_epoch_and_revision() {
    let (_a, path_a) = database();
    let (_b, path_b) = database();
    let mut a = SafetyJournal::open(&path_a, catalog()).unwrap();
    let mut b = SafetyJournal::open(&path_b, catalog()).unwrap();
    uncertain(&mut a, "bench-uart-01");
    uncertain(&mut b, "bench-uart-01");
    let plan_a = a.plan_reconciliation("bench-board-01").unwrap();
    let plan_b = b.plan_reconciliation("bench-board-01").unwrap();
    assert_eq!(plan_a.epoch(), plan_b.epoch());
    assert_eq!(plan_a.block(), plan_b.block());
    assert_eq!(
        apply(&mut b, &plan_a),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    apply(&mut b, &plan_b).unwrap();
}

#[test]
fn audit_failure_rolls_back_block_removal_including_after_restart() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = uncertain(&mut journal, "bench-uart-01");
    let block = journal.blocked_group("bench-board-01").unwrap();
    let events = journal.audit_events().unwrap();
    drop(journal);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch("CREATE TRIGGER fail_local_recovery BEFORE INSERT ON audit WHEN NEW.principal_id = 'operator' BEGIN SELECT RAISE(ABORT, 'injected audit failure'); END;").unwrap();
    drop(sql);
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let plan = journal.plan_reconciliation("bench-board-01").unwrap();
    assert_eq!(apply(&mut journal, &plan), Err(JournalError::Unavailable));
    assert_eq!(journal.blocked_group("bench-board-01").unwrap(), block);
    assert_eq!(journal.audit_events().unwrap(), events);
    assert_eq!(
        journal.job(&context("alice"), job.as_str()).unwrap().state,
        JobState::OutcomeUnknown
    );
    drop(journal);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(journal.blocked_group("bench-board-01").unwrap(), block);
    assert_eq!(journal.audit_events().unwrap(), events);
}

#[test]
fn queued_and_running_jobs_in_same_physical_group_prevent_reconciliation() {
    for state in ["queued", "running"] {
        let (_dir, path) = database();
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        journal
            .record_queued(&context("alice"), "bench-uart-01")
            .unwrap();
        drop(journal);
        // Fault fixture: insert an active sibling after startup's unfinished-job
        // snapshot was read. No test-only mutation hook in the production API.
        let sql = rusqlite::Connection::open(&path).unwrap();
        sql.execute_batch(&format!("CREATE TRIGGER inject_active_sibling AFTER INSERT ON audit WHEN NEW.action = 'recovered' AND NEW.principal_id IS NULL BEGIN INSERT INTO jobs (id, epoch, owner_id, request_id, device_id, group_id, state) VALUES ('active-sibling', NEW.epoch, 'alice', 'fault-fixture', 'bench-probe-01', 'bench-board-01', '{state}'); END;")).unwrap();
        drop(sql);
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        let plan = journal.plan_reconciliation("bench-board-01").unwrap();
        let events = journal.audit_events().unwrap();
        assert_eq!(apply(&mut journal, &plan), Err(ErrorCode::Busy.into()));
        assert_eq!(
            journal.blocked_group("bench-board-01").unwrap().as_ref(),
            Some(plan.block())
        );
        assert_eq!(journal.audit_events().unwrap(), events);
        assert_eq!(
            journal
                .job(&context("alice"), "active-sibling")
                .unwrap()
                .state,
            if state == "queued" {
                JobState::Queued
            } else {
                JobState::Running
            }
        );
    }
}
