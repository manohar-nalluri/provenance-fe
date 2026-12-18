// ADR: Sam-ADR-014
//! Local Decision Records designed against the hub's mock records (`provenance-be` seed data),
//! one per conflict kind. Used by the `seed_local` binary.

use mongodb::bson::DateTime;

use crate::{
    config::Backend,
    db::{Db, DbError, FileError},
    reconciliation::LocalDbError,
    store::{self, AdrDoc, Status},
};

/// Recorded as the author of every seeded record.
const SEED_AUTHOR: &str = "local-seed@example.com";

const SPEC_PAYMENT_RETRIES: &str = "3fa9c2d1_Spec_001_payment-retries";
const SPEC_REFUNDS: &str = "3fa9c2d1_Spec_002_refund-policy";

#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    #[error("the Project identifier is empty")]
    EmptyIdentifier,
    #[error(transparent)]
    Local(#[from] LocalDbError),
}

impl From<DbError> for SeedError {
    fn from(e: DbError) -> Self {
        SeedError::Local(e.into())
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn seed_adrs(project_id: mongodb::bson::oid::ObjectId, now: DateTime) -> Vec<AdrDoc> {
    let adr = |adr_id: &str, status: Status, title: &str, decisions_taken: &str| AdrDoc {
        project_id,
        adr_id: adr_id.to_owned(),
        status,
        title: title.to_owned(),
        problem_statement: "Describes why this decision was needed.".to_owned(),
        decisions_taken: decisions_taken.to_owned(),
        alternate_decisions: "None considered.".to_owned(),
        consequences: "Follow the decision in the affected code.".to_owned(),
        affects: Vec::new(),
        concepts: Vec::new(),
        rules: Vec::new(),
        rule_checks: Vec::new(),
        spec: None,
        supersedes: Vec::new(),
        superseded_by: None,
        created_by: SEED_AUTHOR.to_owned(),
        updated_by: SEED_AUTHOR.to_owned(),
        created_at: now,
        updated_at: now,
        pushed_at: None,
    };
    vec![
        // Same as the hub's Sam_ADR_001 except the wording of Decisions: an Agent can resolve it.
        AdrDoc {
            affects: strings(&["src/notifications/"]),
            concepts: strings(&["Payment Retry"]),
            spec: Some(SPEC_PAYMENT_RETRIES.to_owned()),
            ..adr(
                "Sam_ADR_001",
                Status::Accepted,
                "Retry failed payments",
                "A failed charge gets up to three retries, each after a longer wait than the last.",
            )
        },
        // Decisions and status differ from the hub's Sam_ADR_002: only a person can resolve it.
        AdrDoc {
            affects: strings(&["src/refunds/"]),
            concepts: strings(&["Refund", "Ledger"]),
            spec: Some(SPEC_REFUNDS.to_owned()),
            ..adr(
                "Sam_ADR_002",
                Status::Pending,
                "Issue refunds once",
                "Allow a charge to be refunded in several parts until its total is returned.",
            )
        },
        // A new id whose Affects overlap the hub's Sam_ADR_003 with different Rules.
        AdrDoc {
            affects: strings(&["src/payments/"]),
            concepts: strings(&["Payment Retry"]),
            rules: strings(&["retries use fixed delay"]),
            spec: Some(SPEC_PAYMENT_RETRIES.to_owned()),
            ..adr(
                "Sam_ADR_020",
                Status::Accepted,
                "Fixed delay between retries",
                "Wait the same fixed delay before every payment retry.",
            )
        },
    ]
}

async fn insert_doc<T: serde::Serialize + Send + Sync>(
    db: &Db,
    collection: &str,
    doc: &T,
) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => {
            db.collection::<T>(collection).insert_one(doc).await?;
        }
        Db::File(file) => file
            .write(|docs| docs.insert(collection, doc).map(|_| ()))
            .map_err(|e: FileError| DbError::from(e))?,
    }
    Ok(())
}

async fn insert_unsent(db: &Db, adr: &AdrDoc) -> Result<(), DbError> {
    insert_doc(db, store::ADRS, adr).await
}

/// Links the Project `identifier` and inserts the seed Decision Records that are not there yet,
/// unsent (never pushed). Records already present are left as they are.
///
/// Args:
///     backend: Where the Local DB lives.
///     identifier: The Project's normalized git remote.
///
/// Returns:
///     How many records were inserted.
pub async fn seed_local_adrs(backend: &Backend, identifier: &str) -> Result<usize, SeedError> {
    let identifier = identifier.trim();
    if identifier.is_empty() {
        return Err(SeedError::EmptyIdentifier);
    }
    let db = Db::open(backend).await?;
    store::link_project(&db, identifier).await?;
    let project = store::find_project(&db, identifier)
        .await?
        .ok_or_else(|| LocalDbError::NotLinked(identifier.to_owned()))?;
    let mut inserted = 0;
    let now = DateTime::now();
    let adrs = match crate::seed_hunt::mocks(identifier) {
        Some(mocks) => crate::seed_hunt::to_docs(mocks, project.id, now),
        None => seed_adrs(project.id, now),
    };
    // Specs and glossary concepts the hub lacks, stored before the ADRs that cite them.
    for concept in crate::seed_hunt::concepts(identifier, project.id) {
        if !store::concepts(&db, project.id).await?.iter().any(|c| c.concept == concept.concept) {
            insert_doc(&db, store::CONCEPTS, &concept).await?;
        }
    }
    for spec in crate::seed_hunt::specs(identifier, project.id, now) {
        if store::find_spec(&db, project.id, &spec.spec_id).await?.is_none() {
            insert_doc(&db, store::SPECS, &spec).await?;
        }
    }
    for adr in adrs {
        if store::find_adr(&db, project.id, &adr.adr_id)
            .await?
            .is_none()
        {
            insert_unsent(&db, &adr).await?;
            inserted += 1;
        }
    }
    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        conflict::ConflictKind,
        reconciliation::{HubAdrRecord, LocalDb},
    };

    const IDENTIFIER: &str = "github.com/acme/shop";

    fn backend() -> (tempfile::TempDir, Backend) {
        let dir = tempfile::tempdir().unwrap();
        let backend = Backend::File(dir.path().join("local.db"));
        (dir, backend)
    }

    fn hub_record(
        adr_id: &str,
        title: &str,
        decisions: &str,
        affects: &[&str],
        rules: &[&str],
    ) -> HubAdrRecord {
        HubAdrRecord {
            adr_id: adr_id.into(),
            status: "accepted".into(),
            title: title.into(),
            problem_statement: "Describes why this decision was needed.".into(),
            decisions_taken: decisions.into(),
            alternate_decisions: "None considered.".into(),
            consequences: "Follow the decision in the affected code.".into(),
            affects: strings(affects),
            concepts: Vec::new(),
            rules: strings(rules),
            rule_checks: None,
            spec: None,
            supersedes: Vec::new(),
            superseded_by: None,
            created_by: "seed@example.com".into(),
            updated_by: "seed@example.com".into(),
            created_at: "2026-12-17T10:00:00Z".into(),
            updated_at: "2026-12-17T10:00:00Z".into(),
        }
    }

    fn hub_adrs() -> Vec<HubAdrRecord> {
        vec![
            hub_record(
                "Sam_ADR_001",
                "Retry failed payments",
                "Retry a failed charge up to three times, waiting longer after each attempt.",
                &["src/notifications/"],
                &[],
            ),
            hub_record(
                "Sam_ADR_002",
                "Issue refunds once",
                "Refund a charge at most once and record the refund in the ledger.",
                &["src/refunds/"],
                &[],
            ),
            hub_record(
                "Sam_ADR_003",
                "Back off between retries",
                "Space payment retries with exponential backoff and reuse the idempotency key.",
                &["src/payments/"],
                &["retries use exponential backoff"],
            ),
            hub_record(
                "Sam_ADR_004",
                "Generate monthly reports",
                "Build the revenue report once per calendar month from the ledger.",
                &["src/reports/"],
                &[],
            ),
        ]
    }

    #[tokio::test]
    async fn seeding_inserts_three_unsent_records_for_the_linked_project() {
        let (_dir, backend) = backend();
        assert_eq!(seed_local_adrs(&backend, IDENTIFIER).await.unwrap(), 3);
        let db = LocalDb::open(&backend).await.unwrap();
        let mut ids: Vec<String> = db
            .unsent_adrs(IDENTIFIER)
            .await
            .unwrap()
            .into_iter()
            .map(|adr| adr.adr_id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["Sam_ADR_001", "Sam_ADR_002", "Sam_ADR_020"]);
    }

    #[tokio::test]
    async fn seeding_twice_inserts_nothing_and_keeps_existing_records() {
        let (_dir, backend) = backend();
        seed_local_adrs(&backend, IDENTIFIER).await.unwrap();
        let db = LocalDb::open(&backend).await.unwrap();
        assert!(
            db.set_status(IDENTIFIER, "Sam_ADR_002", "rejected")
                .await
                .unwrap()
        );
        let before = db.unsent_adrs(IDENTIFIER).await.unwrap();

        assert_eq!(seed_local_adrs(&backend, IDENTIFIER).await.unwrap(), 0);

        assert_eq!(db.unsent_adrs(IDENTIFIER).await.unwrap(), before);
        assert_eq!(before.len(), 3);
    }

    #[tokio::test]
    async fn an_empty_identifier_is_an_error_and_writes_nothing() {
        let (_dir, backend) = backend();
        for identifier in ["", "   "] {
            assert!(matches!(
                seed_local_adrs(&backend, identifier).await,
                Err(SeedError::EmptyIdentifier)
            ));
        }
        let db = LocalDb::open(&backend).await.unwrap();
        assert!(matches!(
            db.unsent_adrs(IDENTIFIER).await,
            Err(LocalDbError::NotLinked(_))
        ));
    }

    #[tokio::test]
    async fn an_unreachable_local_db_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let backend = Backend::File(blocker.join("local.db"));
        assert!(matches!(
            seed_local_adrs(&backend, IDENTIFIER).await,
            Err(SeedError::Local(LocalDbError::Db(_)))
        ));
    }

    #[tokio::test]
    async fn applying_the_hub_records_conflicts_with_the_seed_as_designed() {
        let (_dir, backend) = backend();
        seed_local_adrs(&backend, IDENTIFIER).await.unwrap();
        let db = LocalDb::open(&backend).await.unwrap();

        let outcome = db.apply_hub_adrs(IDENTIFIER, &hub_adrs()).await.unwrap();

        let open = db.open_conflicts(IDENTIFIER).await.unwrap();
        assert_eq!(outcome.conflicts.len(), open.len());
        let pair = |hub: &str, local: &str| {
            open.iter()
                .find(|c| c.hub.adr_id == hub && c.local.adr_id == local)
                .map(|c| c.kind.clone())
        };
        assert_eq!(
            pair("Sam_ADR_001", "Sam_ADR_001"),
            Some(ConflictKind::SameIdDifferentContent)
        );
        assert_eq!(
            pair("Sam_ADR_002", "Sam_ADR_002"),
            Some(ConflictKind::SameIdDifferentContent)
        );
        assert_eq!(
            pair("Sam_ADR_003", "Sam_ADR_020"),
            Some(ConflictKind::OverlappingAffects {
                local_adr_id: "Sam_ADR_020".into()
            })
        );
        assert!(open.iter().all(|c| c.hub.adr_id != "Sam_ADR_004"));
        assert_eq!(open.len(), 3, "exactly the three designed conflicts");
        assert_eq!(outcome.changed, 1, "only Sam_ADR_004 applies silently");
    }
}
