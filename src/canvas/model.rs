use regex::Regex;
use std::{collections::HashSet, sync::LazyLock};

pub const COLUMNS: [&str; 5] = ["DBTypes", "Frontend", "Shared", "Backend", "Other"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    pub status: String,
    pub old_path: String,
    pub path: String,
    pub patch: String,
    pub file_commit: Option<String>,
}

pub fn group(path: &str) -> &'static str {
    let mut parts = path.split('/');
    if !matches!(parts.next(), Some("apps" | "libs" | "pkgs")) {
        return "Other";
    }
    let packages: Vec<_> = parts.take(2).collect();
    if packages
        .iter()
        .any(|p| matches!(*p, "dbtypes" | "db-types"))
    {
        return "DBTypes";
    }
    if packages.iter().any(|p| p.contains("-frontend")) {
        return "Frontend";
    }
    if packages.iter().any(|p| {
        p.contains("-backend")
            || ["-worker", "-jobs", "-agent", "-importer"]
                .iter()
                .any(|s| p.ends_with(s))
    }) {
        return "Backend";
    }
    if packages.iter().any(|p| p.ends_with("-shared")) {
        return "Shared";
    }
    if packages.iter().any(|p| {
        matches!(
            *p,
            "app"
                | "browser"
                | "mobile"
                | "public-pages"
                | "share-page"
                | "storybook"
                | "support-center"
                | "website-widgets"
        )
    }) {
        return "Frontend";
    }
    if packages
        .iter()
        .any(|p| matches!(*p, "api" | "cli" | "firestore-triggers"))
    {
        return "Backend";
    }
    "Other"
}

pub fn is_spec(path: &str) -> bool {
    static SPEC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[._-](spec|test)\.").unwrap());
    let lower = path.to_lowercase();
    let mut parts = lower.rsplit('/');
    let name = parts.next().unwrap_or_default();
    name.starts_with("test_")
        || SPEC.is_match(name)
        || parts.any(|p| matches!(p, "spec" | "specs" | "__tests__" | "__snapshots__"))
}

#[derive(Clone, Copy, Default)]
pub(super) struct FileFilters {
    pub specs: bool,
    pub translations: bool,
    pub indexes: bool,
}

impl FileFilters {
    pub fn hides(&self, path: &str) -> bool {
        (self.indexes && path.rsplit('/').next() == Some("index.ts"))
            || (self.translations && is_translation(path))
            || (self.specs && is_spec(path))
    }
}

fn is_translation(path: &str) -> bool {
    static RESOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix-u)
            (?: \.(?:po|pot|mo|xliff|xlf|ftl|arb|strings|stringsdict|xcstrings)
              | (?:^|/)(?:locales?|translations?|i18n|l10n)/(?su:.*)\.(?:json|ya?ml|xml|properties)
            )\z",
        )
        .unwrap()
    });
    RESOURCE.is_match(path)
}

pub struct PatchText {
    pub content: String,
    pub preview: PatchPreview,
    /// Tag name and UTF-8 character range. GTK text iter offsets count characters.
    pub ranges: Vec<(&'static str, i32, i32)>,
    // One entry per displayed row. A zero line number means the row has no
    // source on that side (for example, an addition in the pre-image).
    source_lines: Vec<[u64; 2]>,
    section_starts: Vec<usize>,
    review_rows: Vec<usize>,
}

impl PatchText {
    /// Exact source lines edited by Git, excluding context and metadata.
    pub(crate) fn edited_lines(&self, base: bool) -> impl Iterator<Item = usize> + '_ {
        self.review_rows
            .iter()
            .filter_map(move |&row| self.source_line(row, base))
    }

    /// Sorted displayed row IDs. Each +/- row counts once. A file metadata
    /// block (rename, permissions, binary, or empty file) is one review item.
    pub(super) fn review_rows(&self) -> &[usize] {
        &self.review_rows
    }

    pub(super) fn source_row(&self, line: usize, old: bool) -> Option<(usize, &'static str)> {
        if line == 0 {
            return None;
        }
        let side = usize::from(!old);
        let row = self
            .source_lines
            .iter()
            .position(|p| p[side] == line as u64)?;
        let kind = match self.source_lines[row] {
            [0, _] => "add",
            [_, 0] => "del",
            _ => "context",
        };
        Some((row, kind))
    }

    pub(super) fn source_line(&self, row: usize, old: bool) -> Option<usize> {
        let line = self.source_lines.get(row)?[usize::from(!old)];
        usize::try_from(line).ok().filter(|&n| n > 0)
    }

    /// Keep the context local to this hunk: adjacent rendered rows may be
    /// separated by hundreds of source lines in a unified diff.
    pub(super) fn section_rows(&self, row: usize) -> std::ops::Range<usize> {
        let next_hunk = self.section_starts.partition_point(|&start| start <= row);
        let first = self.section_starts[next_hunk - 1];
        let end = self
            .section_starts
            .get(next_hunk)
            .copied()
            .unwrap_or(self.source_lines.len());
        first..end
    }

    pub(super) fn excerpt_rows(&self, row: usize) -> std::ops::Range<usize> {
        let std::ops::Range { start: first, end } = self.section_rows(row);
        if self.source_lines[first] == [0, 0] && self.review_rows.binary_search(&first).is_ok() {
            return first..end;
        }
        row.saturating_sub(4).max(first)..row.saturating_add(6).min(end)
    }
}

/// A contiguous excerpt keeps the displayed old/new line numbers and the
/// character offsets needed for selection and GTK text tags intact.
pub struct PatchPreview {
    pub bytes: std::ops::Range<usize>,
    pub first_char: i32,
    pub first_line: i32,
    pub total_lines: usize,
}

impl PatchPreview {
    fn new(content: &str, first_edit: i32) -> Self {
        const ROWS: usize = 8;
        let edit_byte = content
            .char_indices()
            .nth(first_edit as usize)
            .map_or(0, |(byte, _)| byte);
        let total_lines = content.lines().count();
        let edit_row = content[..edit_byte].bytes().filter(|&b| b == b'\n').count();
        let first = edit_row
            .saturating_sub(1)
            .min(total_lines.saturating_sub(ROWS));
        let mut lines = content.split_inclusive('\n');
        let start: usize = lines.by_ref().take(first).map(str::len).sum();
        let mut end = start + lines.take(ROWS).map(str::len).sum::<usize>();
        if content[..end].ends_with('\n') {
            end -= 1;
        }
        Self {
            bytes: start..end,
            first_char: content[..start].chars().count() as i32,
            first_line: first as i32,
            total_lines,
        }
    }
}

pub(super) fn hunk_lines(header: &str) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    static HUNK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").unwrap());
    let captures = HUNK.captures(header)?;
    let lines = |index: usize| {
        let first = captures[index].parse::<usize>().ok()?;
        let count = captures
            .get(index + 1)
            .map_or("1", |m| m.as_str())
            .parse()
            .ok()?;
        Some(first..first.checked_add(count)?)
    };
    Some((lines(1)?, lines(3)?))
}

pub fn patch_text(raw: &str) -> PatchText {
    let mut numbers = None;
    let mut content = String::new();
    let mut ranges = Vec::new();
    let mut source_lines = Vec::new();
    let mut section_starts = vec![0];
    let mut review_rows = Vec::new();
    let mut offset = 0i32;
    let display = crate::widgets::display_text(raw);
    let has_hunks = display.lines().any(|line| line.starts_with("@@ "));
    for line in display.lines() {
        if line.starts_with("diff --git ") {
            numbers = None;
            section_starts.push(source_lines.len());
            continue;
        }
        if let Some((old, new)) = hunk_lines(line) {
            section_starts.push(source_lines.len());
            numbers = Some((old.start as u64, new.start as u64));
            continue;
        }
        let mut source = [0, 0];
        let kind = match (numbers.as_mut(), line.as_bytes().first()) {
            (Some((old, new)), Some(&prefix @ (b'+' | b'-' | b' '))) => {
                let left = if prefix == b'+' {
                    String::new()
                } else {
                    source[0] = *old;
                    let n = old.to_string();
                    *old = old.saturating_add(1);
                    n
                };
                let right = if prefix == b'-' {
                    String::new()
                } else {
                    source[1] = *new;
                    let n = new.to_string();
                    *new = new.saturating_add(1);
                    n
                };
                content.push_str(&format!("{left:>5} {right:>5}  "));
                offset += (left.len().max(5) + right.len().max(5) + 3) as i32;
                match prefix {
                    b'+' => "add",
                    b'-' => "del",
                    _ => "context",
                }
            }
            (Some(_), _) => "context",
            _ if [
                "Binary files",
                "GIT binary",
                "rename ",
                "copy ",
                "similarity ",
                "old mode",
                "new mode",
            ]
            .iter()
            .any(|s| line.starts_with(s))
                || ((line.starts_with("new file mode ")
                    || line.starts_with("deleted file mode "))
                    && (!has_hunks || !line.ends_with(" 100644"))) =>
            {
                "context"
            }
            _ => continue,
        };
        if matches!(kind, "add" | "del")
            || (numbers.is_none() && section_starts.last() == Some(&source_lines.len()))
        {
            review_rows.push(source_lines.len());
        }
        source_lines.push(source);
        content.push_str(line);
        content.push('\n');
        offset += line.chars().count() as i32 + 1;
        // Consecutive lines of one kind share a single TextTag range.
        match ranges.last_mut() {
            Some((previous, _, end)) if *previous == kind => *end = offset,
            _ => {
                let start = ranges.last().map_or(0, |&(_, _, end)| end);
                ranges.push((kind, start, offset));
            }
        }
    }
    if let Some((_, _, end)) = ranges.last_mut() {
        content.pop();
        *end -= 1;
    } else {
        content.push_str("No text hunks (binary, rename, mode change, or empty file).");
        ranges.push(("context", 0, content.len() as i32));
        source_lines.push([0, 0]);
    }
    if review_rows.is_empty() {
        review_rows.push(0);
    }
    let first_edit = ranges
        .iter()
        .find(|(kind, _, _)| matches!(*kind, "add" | "del"))
        .map_or(0, |range| range.1);
    let preview = PatchPreview::new(&content, first_edit);
    PatchText {
        content,
        ranges,
        preview,
        source_lines,
        section_starts,
        review_rows,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A card's vertical extent in the unzoomed folder layout. Slots are ordered
/// by column, then by path. Camera offsets and drawn pixel bounds never enter here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Slot {
    pub file: usize,
    pub column: usize,
    pub top: i64,
    pub bottom: i64,
}

#[derive(Default)]
pub(super) struct Navigation {
    slots: Vec<Slot>,
    anchor: Option<i64>,
}

impl Navigation {
    pub fn set_layout(&mut self, slots: Vec<Slot>) {
        if self.slots != slots {
            self.slots = slots;
            self.reset_anchor();
        }
    }

    pub fn reset_anchor(&mut self) {
        self.anchor = None;
    }

    /// Only cards in the current filtered layout are eligible, even when the
    /// persisted marker set also contains files hidden by a file filter.
    pub fn next_unviewed(&self, file: usize, viewed: &HashSet<usize>) -> Option<usize> {
        let index = self.slots.iter().position(|slot| slot.file == file)?;
        let column = self.slots[index].column;
        self.slots[index + 1..]
            .iter()
            .take_while(|slot| slot.column == column)
            .find(|slot| !viewed.contains(&slot.file))
            .map(|slot| slot.file)
    }

    pub fn step(&mut self, file: usize, direction: &str) -> Option<usize> {
        let index = self.slots.iter().position(|slot| slot.file == file)?;
        let current = self.slots[index];
        if direction == "up" || direction == "down" {
            let row = if direction == "up" {
                index.checked_sub(1)?
            } else {
                index + 1
            };
            let next = self.slots.get(row).filter(|s| s.column == current.column)?;
            self.anchor = None;
            return Some(next.file);
        }

        let column = match direction {
            "left" => self.slots[..index]
                .iter()
                .rev()
                .find(|s| s.column < current.column),
            "right" => self.slots[index + 1..]
                .iter()
                .find(|s| s.column > current.column),
            _ => None,
        }?
        .column;
        // Preserve the starting row across a tall card, or a short column, so
        // Left/Right can retrace a route without drifting up to that card's top.
        let y = self.anchor.unwrap_or(current.top);
        let next = self
            .slots
            .iter()
            .filter(|s| s.column == column)
            .min_by_key(|s| {
                let edge_distance = (s.top - y).max(y - s.bottom).max(0);
                (edge_distance, s.top.abs_diff(y))
            })?;
        self.anchor = Some(y);
        Some(next.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_retains_edit_and_offsets_across_unicode_and_long_context() {
        let mut diff = String::from("@@ -1,14 +1,14 @@\n");
        for _ in 0..11 {
            diff.push_str(" naïve context\n");
        }
        diff.push_str("-before\n+after\n tail\n");
        let patch = patch_text(&diff);
        let preview = &patch.preview;
        let text = &patch.content[preview.bytes.clone()];
        assert_eq!(text.lines().count(), 8);
        assert!(text.contains("-before") && text.contains("+after"));
        assert_eq!(
            patch.content[..preview.bytes.start].chars().count(),
            preview.first_char as usize
        );
        assert_eq!(preview.first_line, 6);
    }
    #[test]
    fn grouping_and_specs() {
        assert_eq!(
            group("pkgs/support-center/support-center-backend-shared/x"),
            "Backend"
        );
        assert_eq!(group("pkgs/chat/chat-frontend-web/x"), "Frontend");
        assert_eq!(group("pkgs/demo-shared/x"), "Shared");
        assert_eq!(group("apps/app/x"), "Frontend");
        assert_eq!(group("apps/api/x"), "Backend");
        assert_eq!(group("pkgs/db-types/x"), "DBTypes");
        for p in [
            "A/B.SPEC.ts",
            "dir/test_thing.py",
            "a/__snapshots__/b",
            "a/my-test.go",
        ] {
            assert!(is_spec(p));
        }
        assert!(!is_spec("a/specification.rs"));
    }
    #[test]
    fn file_filters_hide_the_union_of_enabled_categories() {
        for mask in 0..8 {
            let filters = FileFilters {
                specs: mask & 1 != 0,
                translations: mask & 2 != 0,
                indexes: mask & 4 != 0,
            };
            for (path, categories) in [
                ("feature.spec.ts", 1),
                ("pkgs/app/locales/de/messages.json", 2),
                ("index.ts", 4),
                ("src/__tests__/index.ts", 5),
                ("spec/translations/de.yml", 3),
                ("src/myindex.ts", 0),
                ("src/Index.ts", 0),
                ("src/index.tsx", 0),
            ] {
                assert_eq!(filters.hides(path), mask & categories != 0, "{path}");
                assert!(!FileFilters::default().hides(path));
            }
        }
    }

    #[test]
    fn translations_distinguish_catalogs_from_code_and_unrelated_data() {
        for path in [
            "locale/de.json",
            "app/I18N/de/form.yaml",
            "translation/es.xml",
            "L10N/pt.properties",
            "messages/da.PO",
            "resources/messages.xliff",
            "app/en.lproj/InfoPlist.strings",
            "Localizable.xcstrings",
        ] {
            assert!(is_translation(path), "{path}");
        }
        for path in [
            "src/i18n/index.ts",
            "locales/loader.rs",
            "app/my-locales/de.json",
            "settings/en.json",
            "messages.po.bak",
        ] {
            assert!(!is_translation(path), "{path}");
        }
    }
    #[test]
    fn nul_in_a_text_diff_keeps_search_and_tag_offsets_without_changing_the_raw_patch() {
        let file = FilePatch {
            status: "M".into(),
            old_path: "text.dat".into(),
            path: "text.dat".into(),
            patch: "@@ -1 +1 @@\n-old\0猫\n+new\0😀\n".into(),
            file_commit: None,
        };
        let displayed = patch_text(&file.patch);
        assert!(file.patch.contains('\0'));
        assert!(!displayed.content.contains('\0'));
        assert!(displayed.content.ends_with("+new�😀"));
        let chars: Vec<_> = displayed.content.chars().collect();
        let (kind, start, end) = displayed.ranges[1];
        assert_eq!(kind, "add");
        assert_eq!(end as usize, chars.len());
        assert!(chars[start as usize..end as usize]
            .iter()
            .collect::<String>()
            .ends_with("+new�😀"));
    }

    #[test]
    fn numbered_unicode_patch_and_metadata() {
        let patch = patch_text(
            "--- a/x\n+++ b/x\n@@ -42,2 +8,2 @@ function\n-ä\n+😀\n same\n@@ -90 +1 @@\n+猫",
        );
        assert_eq!(
            patch.content,
            "   42        -ä\n          8  +😀\n   43     9   same\n          1  +猫"
        );
        assert_eq!(
            patch.ranges.last().unwrap().2,
            patch.content.chars().count() as i32
        );
        assert_eq!(patch.ranges.len(), 4);
        assert!(patch_text("old mode 100644")
            .content
            .starts_with("old mode"));
    }

    #[test]
    fn review_counts_only_changed_rows_and_keeps_metadata_visible_as_one_item() {
        let p = patch_text("diff --git a/a b/b\nsimilarity index 80%\nrename from a\nrename to b\n--- a/a\n+++ b/b\n@@ -2,2 +2,2 @@\n context\n-old\n+new\n\\ No newline at end of file\n@@ -50 +50 @@\n-tail\n+end\n");
        assert_eq!(p.review_rows(), &[0, 4, 5, 7, 8]);
        assert_eq!(p.excerpt_rows(0), 0..3);
        assert_eq!(p.excerpt_rows(5), 3..7);
        assert_eq!(p.excerpt_rows(7), 7..9);
        for raw in [
            "",
            "old mode 100644\nnew mode 100755",
            "Binary files a/f and b/f differ",
            "new file mode 100644",
        ] {
            let p = patch_text(raw);
            assert_eq!(p.review_rows(), &[0]);
            assert_eq!(p.excerpt_rows(0), 0..p.content.lines().count());
        }
    }

    #[test]
    fn type_change_compares_both_sections_without_counting_patch_headers() {
        let raw = "diff --git a/f b/f\ndeleted file mode 100644\n--- a/f\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\ndiff --git a/f b/f\nnew file mode 120000\n--- /dev/null\n+++ b/f\n@@ -0,0 +1 @@\n+target\n";
        let hunks = super::super::patch_hunks(raw);
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].additions, hunks[0].deletions), (0, 1));
        assert_eq!((hunks[1].additions, hunks[1].deletions), (1, 0));
        assert_eq!(&raw[hunks[0].bytes.clone()], "@@ -1 +0,0 @@\n-old\n");
        let p = patch_text(raw);
        assert_eq!(p.review_rows(), &[0, 1, 2]);
        assert_eq!(p.excerpt_rows(0), 0..1);
        assert_eq!(p.excerpt_rows(1), 1..2);
        assert_eq!(p.excerpt_rows(2), 2..3);
        assert!(!p.content.contains("/dev/null"));
    }
    fn map(rows: &[(usize, i64, i64)]) -> Vec<Slot> {
        rows.iter()
            .enumerate()
            .map(|(file, &(column, top, bottom))| Slot {
                file,
                column,
                top,
                bottom,
            })
            .collect()
    }

    #[test]
    fn marking_viewed_only_advances_to_visible_unread_cards_below_in_this_column() {
        let mut nav = Navigation::default();
        let mut slots = map(&[
            (0, 0, 10),
            (0, 20, 30),
            (0, 40, 50),
            (0, 60, 70),
            (2, 0, 10),
        ]);
        slots.remove(1); // A test file hidden from the current map.
        nav.set_layout(slots);
        assert_eq!(nav.next_unviewed(0, &HashSet::from([0, 2])), Some(3));
        assert_eq!(nav.next_unviewed(0, &HashSet::from([0, 2, 3])), None);
        assert_eq!(nav.next_unviewed(3, &HashSet::from([3])), None);
        assert_eq!(nav.next_unviewed(1, &HashSet::new()), None);
    }

    #[test]
    fn lateral_navigation_only_enters_the_adjacent_populated_column() {
        let slots = map(&[(0, 40, 60), (0, 120, 160), (2, 300, 380), (4, 40, 900)]);
        let mut nav = Navigation::default();
        nav.set_layout(slots);
        assert_eq!(nav.step(0, "right"), Some(2));
        assert_eq!(nav.step(2, "right"), Some(3));
        assert_eq!(nav.step(3, "right"), None);
        assert_eq!(nav.step(0, "left"), None);
        assert_eq!(nav.step(1, "down"), None);
        assert_eq!(nav.step(0, "up"), None);
        assert_eq!(nav.step(0, "down"), Some(1));
        assert_eq!(nav.step(1, "up"), Some(0));
    }

    #[test]
    fn horizontal_moves_retrace_the_row_through_tall_cards_and_zoom() {
        let slots = map(&[
            (0, 20, 80),
            (0, 100, 160),
            (0, 400, 550),
            (1, 1, 1000),
            (3, 40, 80),
            (3, 340, 390),
            (3, 401, 470),
        ]);
        let mut nav = Navigation::default();
        nav.set_layout(slots.clone());
        assert_eq!(nav.step(2, "right"), Some(3));
        // Zooming and panning leave the logical layout and anchor untouched.
        nav.set_layout(slots);
        assert_eq!(nav.step(3, "right"), Some(6));
        assert_eq!(nav.step(6, "left"), Some(3));
        assert_eq!(nav.step(3, "left"), Some(2));
        assert_eq!(nav.step(2, "up"), Some(1));
        assert_eq!(nav.step(1, "right"), Some(3));
        assert_eq!(nav.step(3, "right"), Some(4));
    }

    #[test]
    fn explicit_selection_and_changed_layout_reset_the_horizontal_anchor() {
        let slots = map(&[(0, 20, 60), (1, 0, 450), (2, 10, 25), (2, 100, 450)]);
        let mut nav = Navigation::default();
        nav.set_layout(slots.clone());
        assert_eq!(nav.step(3, "left"), Some(1));
        nav.reset_anchor(); // click or Files/search jump onto the tall card
        assert_eq!(nav.step(1, "right"), Some(2));
        nav.reset_anchor();
        assert_eq!(nav.step(3, "left"), Some(1));
        let mut collapsed = slots;
        collapsed[1].bottom = 30;
        nav.set_layout(collapsed);
        assert_eq!(nav.step(1, "right"), Some(2));
    }
}
