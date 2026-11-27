use super::{box_review::BoxReview, FilePatch, PatchText};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt::Write};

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

    fn effective_rows(
        &self,
        db: &Connection,
        file: &FilePatch,
        digest: &str,
        all: &[usize],
    ) -> rusqlite::Result<HashSet<usize>> {
        let mut result = self.manual_rows(db, file, digest, all)?;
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
            result.extend(Self::decode_rows(&group?, all)?);
        }
        Ok(result)
    }

    #[cfg(test)]
    fn viewed(&self, file: &FilePatch) -> rusqlite::Result<bool> {
        Ok(matches!(
            self.saved(&self.db, file, &fingerprint(file))?,
            Some(Saved::Viewed)
        ))
    }

    pub fn approved_rows(
        &self,
        file: &FilePatch,
        all: &[usize],
    ) -> rusqlite::Result<HashSet<usize>> {
        let tx = self.db.unchecked_transaction()?;
        let rows = self.effective_rows(&tx, file, &fingerprint(file), all)?;
        tx.commit()?;
        Ok(rows)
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
    ) -> rusqlite::Result<Vec<(usize, HashSet<usize>)>> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        let file = item.file.map(|i| &files[i]);
        let digest = file.map(fingerprint);
        if approved {
            let rows = serde_json::to_string(&item.rows)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            tx.execute("INSERT OR REPLACE INTO approved_boxes(scope,merge_oid,head,box_key,path,fingerprint,file_commit,approved_rows)
                VALUES(?,?,?,?,?,?,?,?)", params![self.scope, self.merge, self.head, item.key,
                file.map(|f| &f.path), digest, file.and_then(|f| f.file_commit.as_ref()), rows])?;
        } else {
            tx.execute(
                "DELETE FROM approved_boxes WHERE scope=? AND merge_oid=? AND head=? AND box_key=?",
                params![self.scope, self.merge, self.head, item.key],
            )?;
        }
        let mut result = Vec::new();
        if let (Some(i), Some(digest)) = (item.file, digest) {
            result.push((
                i,
                self.effective_rows(&tx, &files[i], &digest, patches[i].review_rows())?,
            ));
        }
        tx.commit()?;
        Ok(result)
    }

    pub fn set_rows(
        &self,
        file: &FilePatch,
        all: &[usize],
        rows: &[usize],
        approved: bool,
    ) -> rusqlite::Result<HashSet<usize>> {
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
        let result = self.effective_rows(&tx, file, &digest, all)?;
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
                first.set_rows(&f, &all, &[0, 1, 0, 99], true).unwrap(),
                HashSet::from([0, 1])
            );
            assert!(!first.viewed(&f).unwrap());
        }
        let next = persisted(&path, "pr", "unrelated-head");
        let other_window = persisted(&path, "pr", "unrelated-head");
        assert_eq!(next.approved_rows(&f, &all).unwrap(), HashSet::from([0, 1]));
        assert_eq!(next.set_rows(&f, &all, &[1, 2], true).unwrap().len(), 3);
        assert_eq!(
            other_window.set_rows(&f, &all, &[3], true).unwrap().len(),
            4
        );
        assert!(next.viewed(&f).unwrap());
        assert_eq!(
            next.set_rows(&f, &all, &[2], false).unwrap(),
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
            progress.set_rows(&f, &[2, 5], &[5], false).unwrap(),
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
                file: Some(0),
                rows: rows.into(),
            };
            p.set_box(&item, &files, &patches, flag)
                .unwrap()
                .remove(0)
                .1
        };

        first.set_rows(&files[0], all, &[2], true).unwrap();
        assert_eq!(
            write(&first, "one", &[0, 1], true),
            HashSet::from([0, 1, 2])
        );
        assert_eq!(write(&other, "two", &[1, 2, 3], true).len(), 4);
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
            file: None,
            rows: vec![],
        };
        let changed = BoxReview {
            key: "edited".into(),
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
}
