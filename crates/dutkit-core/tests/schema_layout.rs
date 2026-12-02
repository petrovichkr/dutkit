use dutkit_core::{
    config::Config,
    resources::DeviceCatalog,
    storage::{JournalContext, SafetyJournal},
};
use dutkit_protocol::Id;

fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}

#[test]
fn claimed_current_schema_missing_exchange_layout_is_rejected_before_recovery_mutates_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let context = JournalContext::new(
        Id::try_from("alice".to_owned()).unwrap(),
        Id::try_from("queued".to_owned()).unwrap(),
    );
    let job = journal.record_queued(&context, "bench-uart-01").unwrap();
    drop(journal);
    let database = rusqlite::Connection::open(&path).unwrap();
    database
        .execute("DROP TABLE exchange_requests", [])
        .unwrap();
    let before: i64 = database
        .query_row("SELECT epoch FROM metadata", [], |r| r.get(0))
        .unwrap();
    drop(database);
    let result = SafetyJournal::open(&path, catalog());
    assert!(
        result.is_err(),
        "matching schema version alone must not admit an incomplete layout"
    );
    drop(result);
    let database = rusqlite::Connection::open(&path).unwrap();
    let after: i64 = database
        .query_row("SELECT epoch FROM metadata", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    let state: String = database
        .query_row(
            "SELECT state FROM jobs WHERE id=?1",
            [job.id.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "queued");
    assert_eq!(
        database
            .query_row("SELECT count(*) FROM blocks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
