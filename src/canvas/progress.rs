use super::{box_review::BoxReview, FilePatch, PatchText};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt::Write};

mod revisions;
pub(super) use revisions::{BoxChange, BoxChanges};

pub(super) struct Progress {
    db: Connection,
    scope: String,
    merge: String,
    head: String,
}

enum Saved {
    Viewed,
    Partial(String),
}

// Existing rows were hashed by Python json.dumps with default separators and ensure_ascii.
pub(super) fn fingerprint(file: &FilePatch) -> String {
    let mut json = String::from("[");
    for (i, value) in [&file.status, &file.old_path, &file.path, &file.patch]
        .into_iter()
        .enumerate()
    {
        if i != 0 {
            json.push_str(", ");
        }
        json.push('"');
        for c in value.chars() {
            match c {
                '"' => json.push_str("\\\""),
                '\\' => json.push_str("\\\\"),
                '\x08' => json.push_str("\\b"),
                '\x0c' => json.push_str("\\f"),
                '\n' => json.push_str("\\n"),
                '\r' => json.push_str("\\r"),
                '\t' => json.push_str("\\t"),
                ' '..='~' => json.push(c),
                _ => {
                    for unit in c.encode_utf16(&mut [0; 2]) {
                        write!(json, "\\u{unit:04x}").unwrap();
                    }
                }
            }
        }
        json.push('"');
    }
    json.push(']');
    format!("{:x}", Sha256::digest(json))
}

pub(super) struct RowApprovals {
    pub(super) manual: HashSet<usize>,
    pub(super) effective: HashSet<usize>,
}

impl Progress {
    pub fn open(scope: &str, merge: &str, head: &str) -> Result<Self, String> {
        let mut db = if scope.is_empty() {
            Connection::open_in_memory()
        } else {
            let state = crate::backend::state_dir();
            std::fs::create_dir_all(&state).map_err(|e| e.to_string())?;
            Connection::open(state.join("review-progress.sqlite3"))
        }
        .map_err(|e| e.to_string())?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        Self::migrate(&mut db).map_err(|e| e.to_string())?;
        Ok(Self {
            db,
            scope: scope.into(),
            merge: merge.into(),
            head: head.into(),
        })
    }

    fn migrate(db: &mut Connection) -> rusqlite::Result<()> {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS viewed (scope TEXT, path TEXT, fingerprint TEXT, reviewed_head TEXT, file_commit TEXT, PRIMARY KEY(scope,path))")?;
        let cols = tx
            .prepare("PRAGMA table_info(viewed)")?
            .query_map([], |r| r.get(1))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for column in ["reviewed_head", "file_commit"] {
            if !cols.iter().any(|c| c == column) {
                tx.execute_batch(&format!("ALTER TABLE viewed ADD COLUMN {column} TEXT"))?;
            }
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS snippet_progress (
                scope TEXT NOT NULL, path TEXT NOT NULL, fingerprint TEXT NOT NULL,
                reviewed_head TEXT NOT NULL, file_commit TEXT, approved_rows TEXT NOT NULL,
                PRIMARY KEY(scope, path)
            )",
        )?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS approved_boxes (
                scope TEXT NOT NULL, merge_oid TEXT NOT NULL, head TEXT NOT NULL,
                box_key TEXT NOT NULL, path TEXT, fingerprint TEXT, file_commit TEXT,
                approved_rows TEXT NOT NULL, PRIMARY KEY(scope,merge_oid,head,box_key)
            );
            CREATE INDEX IF NOT EXISTS approved_boxes_by_file
                ON approved_boxes(scope,merge_oid,head,path)",
        )?;
        Self::migrate_box_snapshots(&tx)?;
        tx.commit()
    }

    fn saved(
        &self,
        db: &Connection,
        file: &FilePatch,
        digest: &str,
    ) -> rusqlite::Result<Option<Saved>> {
        // A legacy Viewed row covers every current review item. A transaction
        // always replaces that marker and partial progress together.
        db.query_row(
            "SELECT approved_rows FROM (
                SELECT scope,path,fingerprint,reviewed_head,file_commit,NULL AS approved_rows FROM viewed
                UNION ALL
                SELECT scope,path,fingerprint,reviewed_head,file_commit,approved_rows FROM snippet_progress
             ) WHERE scope=?1 AND path=?2 AND fingerprint=?3 AND
                (?4='' OR file_commit=?5 OR (file_commit IS NULL AND ?5 IS NULL AND reviewed_head=?4))
             ORDER BY approved_rows IS NOT NULL LIMIT 1",
            params![self.scope, file.path, digest, self.head, file.file_commit],
            |row| Ok(row.get::<_, Option<String>>(0)?.map_or(Saved::Viewed, Saved::Partial)),
        ).optional()
    }

    fn manual_rows(
        &self,
        db: &Connection,
        file: &FilePatch,
        digest: &str,
        all: &[usize],
    ) -> rusqlite::Result<HashSet<usize>> {
        match self.saved(db, file, digest)? {
            None => Ok(HashSet::new()),
            Some(Saved::Viewed) => Ok(all.iter().copied().collect()),
            Some(Saved::Partial(encoded)) => {
                Ok(Self::decode_rows(&encoded, all)?.into_iter().collect())
            }
        }
    }

    fn decode_rows(encoded: &str, all: &[usize]) -> rusqlite::Result<Vec<usize>> {
        let mut rows: Vec<usize> = serde_json::from_str(encoded).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        rows.retain(|r| all.binary_search(r).is_ok());
        Ok(rows)
    }

    fn row_approvals(
        &self,
        db: &Connection,
        file: &FilePatch,
        digest: &str,
        all: &[usize],
    ) -> rusqlite::Result<RowApprovals> {
        let manual = self.manual_rows(db, file, digest, all)?;
        let mut effective = manual.clone();
        let mut stmt = db.prepare_cached("SELECT approved_rows FROM approved_boxes
            WHERE scope=? AND merge_oid=? AND head=? AND path=? AND fingerprint=? AND file_commit IS ?")?;
        let groups = stmt.query_map(
            params![
                self.scope,
                self.merge,
                self.head,
                file.path,
                digest,
                file.file_commit
            ],
            |r| r.get::<_, String>(0),
        )?;
        for group in groups {
            effective.extend(Self::decode_rows(&group?, all)?);
        }
        Ok(RowApprovals { manual, effective })
    }

    #[cfg(test)]
    fn viewed(&self, file: &FilePatch) -> rusqlite::Result<bool> {
        Ok(matches!(
            self.saved(&self.db, file, &fingerprint(file))?,
            Some(Saved::Viewed)
        ))
    }

    pub(super) fn approvals(
        &self,
        file: &FilePatch,
        all: &[usize],
    ) -> rusqlite::Result<RowApprovals> {
        let tx = self.db.unchecked_transaction()?;
        let rows = self.row_approvals(&tx, file, &fingerprint(file), all)?;
        tx.commit()?;
        Ok(rows)
    }

    #[cfg(test)]
    fn approved_rows(&self, file: &FilePatch, all: &[usize]) -> rusqlite::Result<HashSet<usize>> {
        Ok(self.approvals(file, all)?.effective)
    }

    pub fn approved_boxes(&self) -> rusqlite::Result<HashSet<String>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT box_key FROM approved_boxes WHERE scope=? AND merge_oid=? AND head=?",
        )?;
        let keys = stmt.query_map(params![self.scope, self.merge, self.head], |r| r.get(0))?;
        keys.collect()
    }

    pub fn set_box(
        &self,
        item: &BoxReview,
        files: &[FilePatch],
        patches: &[PatchText],
        approved: bool,
    ) -> rusqlite::Result<Vec<(usize, RowApprovals)>> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let file = item.file.map(|i| &files[i]);
        let digest = file.map(fingerprint);
        if approved {
            self.record_box(&tx, item, file, digest.as_deref())?;
        } else {
            tx.execute(
                "DELETE FROM approved_boxes WHERE scope=? AND merge_oid=? AND head=? AND box_key=?",
                params![self.scope, self.merge, self.head, item.key],
            )?;
        }
        self.mark_box_manual(&tx, &item.key)?;
        let mut result = Vec::new();
        if let (Some(i), Some(digest)) = (item.file, digest) {
            result.push((
                i,
                self.row_approvals(&tx, &files[i], &digest, patches[i].review_rows())?,
            ));
        }
        tx.commit()?;
        Ok(result)
    }

    fn record_box(
        &self,
        tx: &Transaction<'_>,
        item: &BoxReview,
        file: Option<&FilePatch>,
        digest: Option<&str>,
    ) -> rusqlite::Result<()> {
        let rows = serde_json::to_string(&item.rows)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        tx.execute("INSERT OR REPLACE INTO approved_boxes(scope,merge_oid,head,box_key,path,fingerprint,file_commit,approved_rows)
            VALUES(?,?,?,?,?,?,?,?)", params![self.scope, self.merge, self.head, item.key,
            file.map(|f| &f.path), digest, file.and_then(|f| f.file_commit.as_ref()), rows])?;
        Ok(())
    }

    pub fn set_rows(
        &self,
        file: &FilePatch,
        all: &[usize],
        rows: &[usize],
        approved: bool,
    ) -> rusqlite::Result<RowApprovals> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let digest = fingerprint(file);
        let mut result = self.manual_rows(&tx, file, &digest, all)?;
        for row in rows.iter().filter(|r| all.binary_search(r).is_ok()) {
            if approved {
                result.insert(*row);
            } else {
                result.remove(row);
            }
        }
        self.write_rows(
            &tx,
            file,
            &digest,
            !all.is_empty() && result.len() == all.len(),
            &result,
        )?;
        let result = self.row_approvals(&tx, file, &digest, all)?;
        tx.commit()?;
        Ok(result)
    }

    fn write_rows(
        &self,
        tx: &Transaction<'_>,
        file: &FilePatch,
        digest: &str,
        complete: bool,
        rows: &HashSet<usize>,
    ) -> rusqlite::Result<()> {
        if complete {
            tx.execute("INSERT OR REPLACE INTO viewed(scope,path,fingerprint,reviewed_head,file_commit) VALUES(?,?,?,?,?)",
                params![self.scope,file.path,digest,self.head,file.file_commit])?;
        } else {
            tx.execute(
                "DELETE FROM viewed WHERE scope=? AND path=?",
                params![self.scope, file.path],
            )?;
        }
        if !complete && !rows.is_empty() {
            let mut sorted: Vec<_> = rows.iter().copied().collect();
            sorted.sort_unstable();
            let encoded = serde_json::to_string(&sorted)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            tx.execute(
                "INSERT OR REPLACE INTO snippet_progress(scope,path,fingerprint,reviewed_head,file_commit,approved_rows)
                 VALUES(?,?,?,?,?,?)", params![self.scope,file.path,digest,self.head,file.file_commit,encoded],
            )?;
        } else {
            tx.execute(
                "DELETE FROM snippet_progress WHERE scope=? AND path=?",
                params![self.scope, file.path],
            )?;
        }
        Ok(())
    }

    pub fn set(&self, file: &FilePatch, value: bool) -> rusqlite::Result<()> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        self.write_rows(&tx, file, &fingerprint(file), value, &HashSet::new())?;
        if !value {
            // A file reset in the folder view explicitly reopens that file.
            // Context-only boxes don't contribute file changes.
            tx.execute(
                "INSERT OR IGNORE INTO box_file_resets(scope,merge_oid,head,path) VALUES(?,?,?,?)",
                params![self.scope, self.merge, self.head, file.path],
            )?;
            tx.execute("DELETE FROM approved_boxes WHERE scope=? AND merge_oid=? AND head=? AND path=? AND approved_rows!='[]'",
                params![self.scope, self.merge, self.head, file.path])?;
        }
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> FilePatch {
        FilePatch {
            status: "M".into(),
            old_path: "a".into(),
            path: "a".into(),
            patch: "@@ -1 +1 @@\n-old\n+new\n@@ -30 +30 @@\n-last\n+final\n".into(),
            file_commit: Some("first".into()),
        }
    }

    fn persisted(path: &std::path::Path, scope: &str, head: &str) -> Progress {
        let mut db = Connection::open(path).unwrap();
        Progress::migrate(&mut db).unwrap();
        Progress {
            db,
            scope: scope.into(),
            merge: "base".into(),
            head: head.into(),
        }
    }

    #[test]
    fn partial_reviews_survive_reopen_merge_overlaps_and_derive_the_legacy_marker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let f = file();
        let all = [0, 1, 2, 3];
        {
            let first = persisted(&path, "pr", "one");
            assert_eq!(
                first
                    .set_rows(&f, &all, &[0, 1, 0, 99], true)
                    .unwrap()
                    .effective,
                HashSet::from([0, 1])
            );
            assert!(!first.viewed(&f).unwrap());
        }
        let next = persisted(&path, "pr", "unrelated-head");
        let other_window = persisted(&path, "pr", "unrelated-head");
        assert_eq!(next.approved_rows(&f, &all).unwrap(), HashSet::from([0, 1]));
        assert_eq!(
            next.set_rows(&f, &all, &[1, 2], true)
                .unwrap()
                .effective
                .len(),
            3
        );
        assert_eq!(
            other_window
                .set_rows(&f, &all, &[3], true)
                .unwrap()
                .effective
                .len(),
            4
        );
        assert!(next.viewed(&f).unwrap());
        assert_eq!(
            next.set_rows(&f, &all, &[2], false).unwrap().effective,
            HashSet::from([0, 1, 3])
        );
        assert!(!next.viewed(&f).unwrap());
        next.set(&f, false).unwrap();
        assert!(next.approved_rows(&f, &all).unwrap().is_empty());
    }

    #[test]
    fn partial_approval_matches_the_patch_file_commit_and_review_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let progress = persisted(&path, "one", "head");
        let f = file();
        let all = [0, 1, 2, 3];
        progress.set_rows(&f, &all, &[0], true).unwrap();
        let mut changed = f.clone();
        changed.patch.push_str("+more\n");
        assert!(progress.approved_rows(&changed, &all).unwrap().is_empty());
        changed = f.clone();
        changed.file_commit = Some("changed".into());
        assert!(progress.approved_rows(&changed, &all).unwrap().is_empty());
        let other = persisted(&path, "two", "head");
        assert!(other.approved_rows(&f, &all).unwrap().is_empty());
        progress.set(&f, true).unwrap();
        assert_eq!(progress.approved_rows(&f, &all).unwrap().len(), 4);
        progress.set(&f, false).unwrap();
        assert!(progress.approved_rows(&f, &all).unwrap().is_empty());
    }
    #[test]
    fn legacy_fingerprint_and_commit() {
        let f = FilePatch {
            status: "M".into(),
            old_path: "ä".into(),
            path: "猫".into(),
            patch: "😀\n\t\u{7f}".into(),
            file_commit: Some("1".into()),
        };
        assert_eq!(
            fingerprint(&f),
            "bb5e80b66aaf6e460b804f946d72d0899221582456b5d1375671c4a0662ee51f"
        );
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE viewed(scope TEXT,path TEXT,fingerprint TEXT,PRIMARY KEY(scope,path))",
        )
        .unwrap();
        Progress::migrate(&mut db).unwrap();
        let progress = Progress {
            db,
            scope: "pr".into(),
            merge: "base".into(),
            head: "abc".into(),
        };
        progress.set(&f, true).unwrap();
        assert!(progress.viewed(&f).unwrap());
        assert_eq!(
            progress.approved_rows(&f, &[2, 5]).unwrap(),
            HashSet::from([2, 5])
        );
        assert_eq!(
            progress
                .set_rows(&f, &[2, 5], &[5], false)
                .unwrap()
                .effective,
            HashSet::from([2])
        );
        assert!(!progress.viewed(&f).unwrap());
        progress.set_rows(&f, &[2, 5], &[5], true).unwrap();
        assert!(!progress
            .viewed(&FilePatch {
                file_commit: Some("2".into()),
                ..f.clone()
            })
            .unwrap());
        progress.set(&f, false).unwrap();
        assert!(!progress.viewed(&f).unwrap());
    }

    #[test]
    fn box_undo_preserves_shared_rows_and_explicit_file_progress_across_windows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let first = persisted(&path, "review", "head");
        let other = persisted(&path, "review", "head");
        let files = vec![file()];
        let patches = vec![crate::canvas::model::patch_text(&files[0].patch)];
        let all = patches[0].review_rows();
        let write = |p: &Progress, key: &str, rows: &[usize], flag: bool| {
            let item = BoxReview {
                key: key.into(),
                operation: key.into(),
                occurrence: String::new(),
                signature: None,
                source: None,
                file: Some(0),
                rows: rows.into(),
            };
            p.set_box(&item, &files, &patches, flag)
                .unwrap()
                .remove(0)
                .1
                .effective
        };

        first.set_rows(&files[0], all, &[2], true).unwrap();
        assert_eq!(
            write(&first, "one", &[0, 1], true),
            HashSet::from([0, 1, 2])
        );
        assert_eq!(write(&other, "two", &[1, 2, 3], true).len(), 4);
        assert_eq!(other.approved_boxes().unwrap().len(), 2);
        let overlap = other.set_rows(&files[0], all, &[1], true).unwrap();
        assert_eq!(overlap.manual, HashSet::from([1, 2]));
        let overlap = other.set_rows(&files[0], all, &[1], false).unwrap();
        assert_eq!(overlap.manual, HashSet::from([2]));
        assert_eq!(overlap.effective, HashSet::from([0, 1, 2, 3]));
        assert_eq!(other.approved_boxes().unwrap().len(), 2);
        assert_eq!(
            write(&first, "one", &[0, 1], false),
            HashSet::from([1, 2, 3])
        );
        assert_eq!(write(&first, "two", &[1, 2, 3], false), HashSet::from([2]));
        assert!(other.approved_boxes().unwrap().is_empty());
        first.set(&files[0], true).unwrap();
        write(&first, "one", &[0, 1], true);
        assert_eq!(write(&other, "one", &[0, 1], false).len(), 4);
        write(&first, "one", &[0, 1], true);
        other.set(&files[0], false).unwrap();
        assert!(first.approved_boxes().unwrap().is_empty());
        assert!(first.approved_rows(&files[0], all).unwrap().is_empty());
    }

    #[test]
    fn context_box_records_approval_and_box_rows_are_bound_to_the_comparison_and_patch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let p = persisted(&path, "pr", "head");
        let files = [file()];
        let patches = [crate::canvas::model::patch_text(&files[0].patch)];
        let all = patches[0].review_rows();
        let context = BoxReview {
            key: "unchanged".into(),
            operation: "unchanged".into(),
            occurrence: String::new(),
            signature: None,
            source: None,
            file: None,
            rows: vec![],
        };
        let changed = BoxReview {
            key: "edited".into(),
            operation: "edited".into(),
            occurrence: String::new(),
            signature: None,
            source: None,
            file: Some(0),
            rows: vec![0, 1],
        };
        assert!(p
            .set_box(&context, &files, &patches, true)
            .unwrap()
            .is_empty());
        p.set_box(&changed, &files, &patches, true).unwrap();
        drop(p);
        let reopened = persisted(&path, "pr", "head");
        assert_eq!(
            reopened.approved_boxes().unwrap(),
            HashSet::from([context.key.clone(), changed.key])
        );
        assert_eq!(reopened.approved_rows(&files[0], all).unwrap().len(), 2);
        let mut new_file = files[0].clone();
        new_file.patch.push_str("+another\n");
        assert!(reopened.approved_rows(&new_file, all).unwrap().is_empty());
        let new_head = persisted(&path, "pr", "other-head");
        assert!(new_head.approved_boxes().unwrap().is_empty());
        let mut new_base = persisted(&path, "pr", "head");
        new_base.merge = "new-base".into();
        assert!(new_base.approved_boxes().unwrap().is_empty());
        assert!(new_base.approved_rows(&files[0], all).unwrap().is_empty());
        reopened.set_box(&context, &files, &patches, false).unwrap();
        assert_eq!(reopened.approved_boxes().unwrap().len(), 1);
    }

    fn review_box(key: &str, name: &str, signature: &str, rows: &[usize]) -> BoxReview {
        BoxReview {
            key: key.into(),
            operation: name.into(),
            occurrence: String::new(),
            signature: Some(signature.into()),
            source: Some(format!("source for {signature}")),
            file: Some(0),
            rows: rows.into(),
        }
    }

    #[test]
    fn refresh_carries_only_proven_approvals_and_credits_current_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let p = persisted(&path, "pr", "a");
        let file_a = [file()];
        let patches_a = [crate::canvas::model::patch_text(&file_a[0].patch)];
        let a = vec![vec![
            review_box("1", "connect", "x", &[0, 1]),
            review_box("2", "claim", "y", &[2, 3]),
            review_box("3", "never reviewed", "z", &[]),
        ]];
        // Already reviewed in an older version of Code Flow, before a catalog existed.
        p.set_box(&a[0][0], &file_a, &patches_a, true).unwrap();
        p.set_box(&a[0][1], &file_a, &patches_a, true).unwrap();
        assert!(p.reconcile_boxes(&a, &file_a).unwrap().since_head.is_none());
        let next = persisted(&path, "pr", "b");
        let mut file_b = [file()];
        file_b[0].file_commit = Some("new".into());
        let b = vec![vec![
            review_box("4", "connect", "x", &[2, 3]),
            review_box("5", "claim", "new branch", &[0, 1]),
            review_box("6", "never reviewed", "z", &[]),
            review_box("7", "new operation", "new", &[]),
        ]];
        let comparison = next.reconcile_boxes(&b, &file_b).unwrap();
        assert_eq!(comparison.since_head.as_deref(), Some("a"));
        assert_eq!(comparison.reasons.len(), 2);
        assert_eq!(comparison.reasons["5"], BoxChange::Changed);
        assert_eq!(comparison.previous["5"].head, "a");
        assert_eq!(comparison.previous["5"].source, "source for y");
        assert_eq!(comparison.reasons["7"], BoxChange::New);
        assert_eq!(next.approved_boxes().unwrap(), HashSet::from(["4".into()]));
        assert_eq!(
            next.approved_rows(&file_b[0], &[0, 1, 2, 3]).unwrap(),
            HashSet::from([2, 3])
        );

        next.set_box(&b[0][0], &file_b, &patches_a, false).unwrap();
        next.reconcile_boxes(&b, &file_b).unwrap();
        assert!(next.approved_boxes().unwrap().is_empty());
        p.reconcile_boxes(&a, &file_a).unwrap();
        assert_eq!(p.approved_boxes().unwrap().len(), 2);
        // Reopening A must not overwrite B's undo or move the last real approval.
        let c = persisted(&path, "pr", "c");
        let c_boxes = vec![vec![
            review_box("8", "connect", "x", &[2, 3]),
            review_box("9", "claim", "newer branch", &[0, 1]),
        ]];
        let pending = c.reconcile_boxes(&c_boxes, &file_b).unwrap();
        assert_eq!(pending.since_head.as_deref(), Some("a"));
        assert!(c.approved_boxes().unwrap().is_empty());
        assert!(!pending.reasons.contains_key("8"));
        assert_eq!(pending.previous["9"].head, "a");
        assert_eq!(pending.previous["9"].source, "source for y");

        let folder_first = persisted(&path, "pr", "folder-first");
        c.set_box(&c_boxes[0][0], &file_b, &patches_a, true)
            .unwrap();
        folder_first.set(&file_b[0], false).unwrap();
        folder_first.reconcile_boxes(&c_boxes, &file_b).unwrap();
        assert!(folder_first.approved_boxes().unwrap().is_empty());
        assert!(folder_first
            .approved_rows(&file_b[0], &[0, 1, 2, 3])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn unmatched_and_legacy_sources_never_inherit_approvals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let p = persisted(&path, "pr", "a");
        let files = [file()];
        let patches = [crate::canvas::model::patch_text(&files[0].patch)];
        let a = vec![vec![
            review_box("1", "shared", "x", &[0]),
            review_box("2", "shared", "x", &[0]),
        ]];
        p.set_box(&a[0][0], &files, &patches, true).unwrap();
        let b = persisted(&path, "pr", "b");
        assert_eq!(
            b.uncatalogued_comparison().unwrap(),
            Some(("base".into(), "a".into()))
        );
        assert!(persisted(&path, "other-pr", "b")
            .uncatalogued_comparison()
            .unwrap()
            .is_none());
        let b_boxes = vec![vec![review_box("3", "shared", "x", &[1])]];
        let missing = b.reconcile_boxes(&b_boxes, &files).unwrap();
        assert_eq!(missing.since_head.as_deref(), Some("a"));
        assert_eq!(missing.reasons["3"], BoxChange::Unmatched);
        assert!(missing.previous.is_empty() && b.approved_boxes().unwrap().is_empty());

        p.reconcile_boxes(&a, &files).unwrap();
        let c = persisted(&path, "pr", "c");
        assert!(c.uncatalogued_comparison().unwrap().is_none());
        let c_boxes = vec![vec![review_box("4", "shared", "x", &[1])]];
        let ambiguous = c.reconcile_boxes(&c_boxes, &files).unwrap();
        assert_eq!(ambiguous.reasons["4"], BoxChange::Unmatched);
        assert!(ambiguous.previous.is_empty() && c.approved_boxes().unwrap().is_empty());
        let another = persisted(&path, "different-pr", "b");
        assert!(another
            .reconcile_boxes(&b_boxes, &files)
            .unwrap()
            .since_head
            .is_none());
    }

    #[test]
    fn opening_a_graph_alone_does_not_establish_a_review_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let files = [file()];
        let patches = [crate::canvas::model::patch_text(&files[0].patch)];
        let a = persisted(&path, "pr", "a");
        let original = vec![vec![review_box("1", "op", "one", &[0])]];
        a.reconcile_boxes(&original, &files).unwrap();
        let b = persisted(&path, "pr", "b");
        let mut next = vec![vec![review_box("2", "op", "two", &[1])]];
        next[0][0].signature = None;
        let unreviewed = b.reconcile_boxes(&next, &files).unwrap();
        assert!(unreviewed.since_head.is_none() && unreviewed.reasons.is_empty());
        b.set_box(&next[0][0], &files, &patches, true).unwrap();
        let mut advanced_base = persisted(&path, "pr", "b");
        advanced_base.merge = "other base".into();
        let mut uncertain = vec![vec![review_box("3", "op", "two", &[1])]];
        uncertain[0][0].signature = None;
        let pending = advanced_base.reconcile_boxes(&uncertain, &files).unwrap();
        assert_eq!(pending.reasons["3"], BoxChange::Unmatched);
        assert!(advanced_base.approved_boxes().unwrap().is_empty());
    }

    #[test]
    fn shared_operations_match_unique_routes_and_conservatively_reopen_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("progress.db");
        let files = [file()];
        let patches = [crate::canvas::model::patch_text(&files[0].patch)];
        let p = persisted(&path, "pr", "a");
        let mut a = vec![vec![
            review_box("1", "shared", "invoice route", &[0, 1]),
            review_box("2", "shared", "credit route", &[2, 3]),
            review_box("3", "ambiguous", "x", &[0]),
            review_box("4", "ambiguous", "x", &[0]),
            review_box("old-ui", "helper", "common", &[0]),
            review_box("old-rpc", "helper", "common", &[0]),
        ]];
        a[0][4].occurrence = "UI".into();
        a[0][5].occurrence = "RPC".into();
        p.reconcile_boxes(&a, &files).unwrap();
        for b in &a[0] {
            p.set_box(b, &files, &patches, true).unwrap();
        }
        let b = persisted(&path, "pr", "b");
        let mut boxes = vec![vec![
            review_box("5", "shared", "new credit route", &[2, 3]),
            review_box("6", "shared", "invoice route", &[0, 1]),
            review_box("7", "ambiguous", "x", &[0]),
            review_box("8", "ambiguous", "x", &[0]),
            review_box("new-rpc", "helper", "common", &[0]),
            review_box("new-ui", "helper", "other call", &[1]),
        ]];
        boxes[0][4].occurrence = "RPC".into();
        boxes[0][5].occurrence = "UI".into();
        let changes = b.reconcile_boxes(&boxes, &files).unwrap();
        assert_eq!(
            b.approved_boxes().unwrap(),
            HashSet::from(["6".into(), "new-rpc".into()])
        );
        assert_eq!(changes.reasons["5"], BoxChange::Changed);
        assert_eq!(changes.previous["5"].source, "source for credit route");
        assert_eq!(changes.reasons["7"], BoxChange::Unmatched);
        assert_eq!(changes.reasons["8"], BoxChange::Unmatched);
        assert_eq!(changes.reasons["new-ui"], BoxChange::Changed);
    }
}
