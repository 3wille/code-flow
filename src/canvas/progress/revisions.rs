use super::{fingerprint, BoxReview, FilePatch, Progress};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::canvas) enum BoxChange {
    Changed,
    New,
    Unmatched,
}

impl BoxChange {
    fn encode(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::New => "new",
            Self::Unmatched => "unmatched",
        }
    }

    fn decode(s: &str) -> Self {
        match s {
            "changed" => Self::Changed,
            "new" => Self::New,
            _ => Self::Unmatched,
        }
    }
}

pub(in crate::canvas) struct ReviewedSource {
    pub head: String,
    pub source: String,
}

#[derive(Default)]
pub(in crate::canvas) struct BoxChanges {
    pub since_head: Option<String>,
    pub reasons: HashMap<String, BoxChange>,
    pub previous: HashMap<String, ReviewedSource>,
}

struct PreviousBox {
    key: String,
    occurrence: String,
    signature: Option<String>,
    approved: bool,
    reason: Option<BoxChange>,
    // Points to the actual approval, possibly several pushes ago.
    origin: Option<(i64, String)>,
}

fn only<T>(mut candidates: impl Iterator<Item = T>) -> Option<T> {
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn unique_by<'a, T>(
    boxes: impl Iterator<Item = &'a T>,
    attribute: impl Fn(&'a T) -> Option<&'a str>,
) -> HashMap<&'a str, Option<&'a T>> {
    let mut candidates = HashMap::new();
    for b in boxes {
        if let Some(key) = attribute(b) {
            candidates
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(b));
        }
    }
    candidates
}

/// A helper may appear more than once with different anchors or call routes.
/// Pair its trigger/caller occurrences, then any uniquely equal signatures.
fn pair_operation<'a, 'b>(
    incoming: &[&'a BoxReview],
    previous: &'b [PreviousBox],
    matches: &mut HashMap<&'a str, &'b PreviousBox>,
) {
    if let ([current], [old]) = (incoming, previous) {
        matches.insert(&current.key, old);
        return;
    }
    let mut used = HashSet::new();
    for occurrence in [true, false] {
        let new_ids = unique_by(
            incoming
                .iter()
                .copied()
                .filter(|b| !matches.contains_key(b.key.as_str())),
            |b| {
                if occurrence {
                    (!b.occurrence.is_empty()).then_some(b.occurrence.as_str())
                } else {
                    b.signature.as_deref()
                }
            },
        );
        let old_ids = unique_by(
            previous.iter().filter(|b| !used.contains(b.key.as_str())),
            |b| {
                if occurrence {
                    (!b.occurrence.is_empty()).then_some(b.occurrence.as_str())
                } else {
                    b.signature.as_deref()
                }
            },
        );
        for (id, item) in new_ids {
            if let (Some(item), Some(Some(old))) = (item, old_ids.get(id)) {
                used.insert(old.key.as_str());
                matches.insert(&item.key, *old);
            }
        }
    }
    let pending = only(
        incoming
            .iter()
            .filter(|b| !matches.contains_key(b.key.as_str())),
    );
    let old = only(previous.iter().filter(|b| !used.contains(b.key.as_str())));
    if let (Some(item), Some(old)) = (pending, old) {
        matches.insert(&item.key, old);
    }
}

impl Progress {
    pub(super) fn migrate_box_snapshots(tx: &Transaction<'_>) -> rusqlite::Result<()> {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS box_snapshots (
                id INTEGER PRIMARY KEY, scope TEXT NOT NULL, merge_oid TEXT NOT NULL,
                head TEXT NOT NULL, diagram TEXT NOT NULL, since_head TEXT,
                UNIQUE(scope,merge_oid,head,diagram)
            );
            CREATE TABLE IF NOT EXISTS snapshot_boxes (
                snapshot INTEGER NOT NULL, box_key TEXT NOT NULL, operation TEXT NOT NULL, occurrence TEXT NOT NULL,
                signature TEXT, source TEXT, reason TEXT, inherited INTEGER NOT NULL,
                origin_snapshot INTEGER, origin_key TEXT, PRIMARY KEY(snapshot,box_key)
            );
            CREATE TABLE IF NOT EXISTS box_file_resets (
                scope TEXT NOT NULL, merge_oid TEXT NOT NULL, head TEXT NOT NULL, path TEXT NOT NULL,
                PRIMARY KEY(scope,merge_oid,head,path)
            )",
        )
    }

    pub(super) fn mark_box_manual(&self, tx: &Transaction<'_>, key: &str) -> rusqlite::Result<()> {
        tx.execute(
            "UPDATE snapshot_boxes SET inherited=0 WHERE box_key=? AND snapshot IN
                (SELECT id FROM box_snapshots WHERE scope=? AND merge_oid=? AND head=?)",
            params![key, self.scope, self.merge, self.head],
        )?;
        Ok(())
    }

    /// Catalog the graph exactly once per comparison and diagram. Existing exact
    /// approvals already join by box_key, including approvals made before migration.
    pub fn reconcile_boxes(
        &self,
        groups: &[Vec<BoxReview>],
        files: &[FilePatch],
    ) -> rusqlite::Result<BoxChanges> {
        let mut keys: Vec<_> = groups.iter().flatten().map(|b| b.key.as_str()).collect();
        if keys.is_empty() {
            return Ok(BoxChanges::default());
        }
        keys.sort_unstable();
        let diagram = format!("{:x}", Sha256::digest(keys.join("\n")));
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let existing: Option<i64> = tx.query_row(
            "SELECT id FROM box_snapshots WHERE scope=? AND merge_oid=? AND head=? AND diagram=?",
            params![self.scope, self.merge, self.head, diagram], |r| r.get(0),
        ).optional()?;
        let snapshot = match existing {
            Some(id) => id,
            None => self.register_snapshot(&tx, groups, files, &diagram)?,
        };
        let changes = Self::snapshot_changes(&tx, snapshot)?;
        tx.commit()?;
        Ok(changes)
    }

    fn prior_snapshot(&self, db: &Connection) -> rusqlite::Result<Option<(i64, String)>> {
        // Only a comparison with review history can start a baseline. Reopening
        // an old graph does not advance its ID or make it the latest review.
        db.query_row(
            "SELECT id, reviewed FROM (
                SELECT s.id, CASE WHEN EXISTS(
                    SELECT 1 FROM approved_boxes a JOIN snapshot_boxes b ON b.box_key=a.box_key
                    WHERE a.scope=s.scope AND a.merge_oid=s.merge_oid AND a.head=s.head
                      AND b.snapshot=s.id AND b.inherited=0
                ) THEN s.head ELSE s.since_head END AS reviewed FROM box_snapshots s
                WHERE s.scope=? AND (s.merge_oid<>? OR s.head<>?)
             ) WHERE reviewed IS NOT NULL ORDER BY id DESC LIMIT 1",
            params![self.scope, self.merge, self.head],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
    }

    fn legacy_comparison(&self, db: &Connection) -> rusqlite::Result<Option<(String, String)>> {
        db.query_row(
            "SELECT a.merge_oid,a.head FROM approved_boxes a WHERE a.scope=?1 AND (a.merge_oid<>?2 OR a.head<>?3)
             AND NOT EXISTS(SELECT 1 FROM box_snapshots s JOIN snapshot_boxes b ON b.snapshot=s.id
                 WHERE s.scope=a.scope AND s.merge_oid=a.merge_oid AND s.head=a.head AND b.box_key=a.box_key)
             ORDER BY a.rowid DESC LIMIT 1",
            params![self.scope, self.merge, self.head], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()
    }

    /// The worker may reconstruct this catalog from its cached diagram and pinned Git objects.
    pub fn uncatalogued_comparison(&self) -> rusqlite::Result<Option<(String, String)>> {
        let current: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM box_snapshots WHERE scope=? AND merge_oid=? AND head=?)",
            params![self.scope, self.merge, self.head],
            |r| r.get(0),
        )?;
        if current || self.prior_snapshot(&self.db)?.is_some() {
            return Ok(None);
        }
        self.legacy_comparison(&self.db)
    }

    fn register_snapshot(
        &self,
        tx: &Transaction<'_>,
        groups: &[Vec<BoxReview>],
        files: &[FilePatch],
        diagram: &str,
    ) -> rusqlite::Result<i64> {
        let prior = self.prior_snapshot(tx)?;
        let previous = prior.as_ref().map(|p| p.0);
        let legacy_head = if previous.is_none() {
            self.legacy_comparison(tx)?.map(|(_, head)| head)
        } else {
            None
        };
        tx.execute(
            "INSERT INTO box_snapshots(scope,merge_oid,head,diagram,since_head) VALUES(?,?,?,?,?)",
            params![
                self.scope,
                self.merge,
                self.head,
                diagram,
                prior.as_ref().map(|p| &p.1).or(legacy_head.as_ref())
            ],
        )?;
        let id = tx.last_insert_rowid();
        let old = Self::previous_boxes(tx, previous)?;
        let mut reset_files = tx
            .prepare("SELECT path FROM box_file_resets WHERE scope=? AND merge_oid=? AND head=?")?;
        let resets = reset_files
            .query_map(params![self.scope, self.merge, self.head], |r| r.get(0))?
            .collect::<rusqlite::Result<HashSet<String>>>()?;
        let mut incoming = HashMap::<&str, Vec<&BoxReview>>::new();
        for item in groups.iter().flatten() {
            incoming.entry(&item.operation).or_default().push(item);
        }
        let mut matches = HashMap::new();
        for (operation, items) in &incoming {
            if let Some(peers) = old.get(*operation) {
                pair_operation(items, peers, &mut matches);
            }
        }
        let mut digests = HashMap::new();
        for item in groups.iter().flatten() {
            let matched = matches.get(item.key.as_str()).copied();
            let same =
                matched.is_some_and(|p| p.signature.is_some() && p.signature == item.signature);
            let reviewed = same && matched.is_some_and(|p| p.approved);
            let reset =
                !item.rows.is_empty() && item.file.is_some_and(|i| resets.contains(&files[i].path));
            let inherit = reviewed && !reset;
            let reason = if legacy_head.is_some() {
                Some(BoxChange::Unmatched)
            } else if previous.is_none() || reviewed {
                None
            } else if let Some(p) = matched {
                if same {
                    // A previously pending box stays pending on subsequent pushes.
                    p.reason
                } else if item.signature.is_none() || p.signature.is_none() {
                    Some(BoxChange::Unmatched)
                } else if !p.approved && p.reason == Some(BoxChange::New) {
                    Some(BoxChange::New)
                } else {
                    Some(BoxChange::Changed)
                }
            } else if !old.contains_key(&item.operation)
                && incoming[item.operation.as_str()].len() == 1
                && item.signature.is_some()
            {
                Some(BoxChange::New)
            } else {
                Some(BoxChange::Unmatched)
            };
            if inherit {
                let file = item.file.map(|i| &files[i]);
                let digest = match item.file {
                    Some(i) => Some(
                        digests
                            .entry(i)
                            .or_insert_with(|| fingerprint(&files[i]))
                            .as_str(),
                    ),
                    None => None,
                };
                self.record_box(tx, item, file, digest)?;
            }
            let origin = matched.and_then(|p| p.origin.as_ref());
            tx.execute(
                "INSERT INTO snapshot_boxes(snapshot,box_key,operation,occurrence,signature,source,reason,inherited,origin_snapshot,origin_key)
                 VALUES(?,?,?,?,?,?,?,?,?,?)",
                params![id, item.key, item.operation, item.occurrence, item.signature, item.source,
                        reason.map(BoxChange::encode), inherit, origin.map(|p| p.0), origin.map(|p| &p.1)],
            )?;
        }
        Ok(id)
    }

    fn previous_boxes(
        tx: &Transaction<'_>,
        previous: Option<i64>,
    ) -> rusqlite::Result<HashMap<String, Vec<PreviousBox>>> {
        let mut boxes = HashMap::<String, Vec<PreviousBox>>::new();
        let mut stmt = tx.prepare(
            "SELECT b.operation,b.signature,b.reason,b.box_key,b.inherited,b.origin_snapshot,
                    b.origin_key,a.box_key IS NOT NULL,b.occurrence
             FROM snapshot_boxes b JOIN box_snapshots s ON s.id=b.snapshot
             LEFT JOIN approved_boxes a ON a.scope=s.scope AND a.merge_oid=s.merge_oid
                      AND a.head=s.head AND a.box_key=b.box_key
             WHERE s.id=?",
        )?;
        let Some(previous) = previous else {
            return Ok(boxes);
        };
        let mut rows = stmt.query([previous])?;
        while let Some(r) = rows.next()? {
            let approved: bool = r.get(7)?;
            let inherited: bool = r.get(4)?;
            let origin = if approved && !inherited {
                Some((previous, r.get(3)?))
            } else {
                r.get::<_, Option<i64>>(5)?
                    .zip(r.get::<_, Option<String>>(6)?)
            };
            boxes.entry(r.get(0)?).or_default().push(PreviousBox {
                key: r.get(3)?,
                occurrence: r.get(8)?,
                signature: r.get(1)?,
                reason: r
                    .get::<_, Option<String>>(2)?
                    .as_deref()
                    .map(BoxChange::decode),
                approved,
                origin,
            });
        }
        Ok(boxes)
    }

    fn snapshot_changes(tx: &Transaction<'_>, snapshot: i64) -> rusqlite::Result<BoxChanges> {
        let since_head = tx.query_row(
            "SELECT since_head FROM box_snapshots WHERE id=?",
            [snapshot],
            |r| r.get(0),
        )?;
        let mut changes = BoxChanges {
            since_head,
            ..BoxChanges::default()
        };
        let mut stmt = tx.prepare(
            "SELECT b.box_key,b.reason,s.head,old.source FROM snapshot_boxes b
             LEFT JOIN box_snapshots s ON s.id=b.origin_snapshot
             LEFT JOIN snapshot_boxes old ON old.snapshot=s.id AND old.box_key=b.origin_key
             WHERE b.snapshot=? AND b.reason IS NOT NULL",
        )?;
        let mut rows = stmt.query([snapshot])?;
        while let Some(r) = rows.next()? {
            let key: String = r.get(0)?;
            if let (Some(head), Some(source)) = (r.get(2)?, r.get(3)?) {
                changes
                    .previous
                    .insert(key.clone(), ReviewedSource { head, source });
            }
            changes
                .reasons
                .insert(key, BoxChange::decode(&r.get::<_, String>(1)?));
        }
        Ok(changes)
    }
}
