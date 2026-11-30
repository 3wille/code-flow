use std::fmt::Write;

/// Diff two saved operation excerpts. Coordinates are relative to each excerpt.
pub(super) fn source_changes(before: &str, after: &str) -> String {
    let old: Vec<_> = before.split_inclusive('\n').collect();
    let new: Vec<_> = after.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let left = &old[prefix..old.len() - suffix];
    let right = &new[prefix..new.len() - suffix];
    let mut rows: Vec<_> = old[..prefix].iter().map(|&s| (' ', s)).collect();
    let width = right.len() + 1;
    // Bound both allocation and GTK-thread work for large whole-file fallbacks.
    // A replacement of the middle still expresses the exact edit in that case.
    if (left.len() + 1).saturating_mul(width) <= 500_000 {
        let mut common = vec![0u32; (left.len() + 1) * width];
        for i in (0..left.len()).rev() {
            for j in (0..right.len()).rev() {
                let at = i * width + j;
                common[at] = if left[i] == right[j] {
                    1 + common[at + width + 1]
                } else {
                    common[at + width].max(common[at + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < left.len() && j < right.len() {
            let at = i * width + j;
            if left[i] == right[j] {
                rows.push((' ', left[i]));
                i += 1;
                j += 1;
            } else if common[at + width] >= common[at + 1] {
                rows.push(('-', left[i]));
                i += 1;
            } else {
                rows.push(('+', right[j]));
                j += 1;
            }
        }
        rows.extend(left[i..].iter().map(|&s| ('-', s)));
        rows.extend(right[j..].iter().map(|&s| ('+', s)));
    } else {
        rows.extend(left.iter().map(|&s| ('-', s)));
        rows.extend(right.iter().map(|&s| ('+', s)));
    }
    rows.extend(old[old.len() - suffix..].iter().map(|&s| (' ', s)));
    let mut output = String::new();
    let (mut old_line, mut new_line, mut hunk) = (1, 1, false);
    for (i, &(kind, line)) in rows.iter().enumerate() {
        let visible = rows[i.saturating_sub(2)..(i + 3).min(rows.len())]
            .iter()
            .any(|(marker, _)| *marker != ' ');
        if visible {
            if !hunk {
                if !output.is_empty() {
                    output.push_str("…\n");
                }
                writeln!(output, "@@ -{old_line} +{new_line} @@").unwrap();
            }
            output.push(kind);
            output.push_str(line.trim_end_matches('\n'));
            output.push('\n');
            if !line.ends_with('\n') && kind != ' ' {
                output.push_str("\\ No newline at end of excerpt\n");
            }
        }
        hunk = visible;
        old_line += usize::from(kind != '+');
        new_line += usize::from(kind != '-');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_distant_edits_and_preserves_reviewed_side_coordinates() {
        let before = "a\nold\nb\nc\nd\nunchanged\ne\nf\ng\nlast\n";
        let after = "a\nnew\nextra\nb\nc\nd\nunchanged\ne\nf\ng\n";
        let patch = source_changes(before, after);
        assert!(patch.contains("-old\n+new\n+extra\n"));
        assert!(!patch.contains("unchanged"));
        assert!(patch.contains("@@ -8 +9 @@\n f\n g\n-last\n"));
    }

    #[test]
    fn additions_deletions_and_terminal_newlines_are_distinct() {
        assert!(source_changes("", "x\n").contains("+x\n"));
        assert!(source_changes("x\n", "").contains("-x\n"));
        assert!(source_changes("x", "x\n").contains("-x\n\\ No newline at end of excerpt\n+x\n"));
        assert!(source_changes("same\n", "same\n").is_empty());
    }
}
