//! Line-based 3-way text merge (diff3) and conflict-marker rendering.
//!
//! Used by the structural merger for leaf members (e.g. a function body) that
//! were modified on both sides: if the two sides touched different lines the
//! changes are combined, otherwise the member is reported as a conflict.

use similar::{capture_diff_slices, Algorithm, DiffTag};
use std::ops::Range;

/// One changed region of a side relative to the base, in base line coordinates.
struct Hunk<'a> {
    /// Base lines `[start, end)` replaced (empty range = pure insertion).
    start: usize,
    end: usize,
    /// The replacement lines taken from the changed side.
    lines: &'a [&'a str],
    ours: bool,
}

impl Hunk<'_> {
    fn is_insertion(&self) -> bool {
        self.start == self.end
    }
}

fn hunks_of<'a>(base: &[&str], side: &'a [&'a str], ours: bool) -> Vec<Hunk<'a>> {
    capture_diff_slices(Algorithm::Myers, base, side)
        .iter()
        .filter_map(|op| {
            let (tag, old, new): (DiffTag, Range<usize>, Range<usize>) = op.as_tag_tuple();
            (tag != DiffTag::Equal).then(|| Hunk {
                start: old.start,
                end: old.end,
                lines: &side[new],
                ours,
            })
        })
        .collect()
}

/// Applies the hunks (all inside `[cs, ce)`, sorted) to the base region.
fn apply(base: &[&str], cs: usize, ce: usize, hunks: &[&Hunk]) -> String {
    let mut out = String::new();
    let mut cursor = cs;
    for h in hunks {
        out.extend(base[cursor..h.start].iter().copied());
        out.extend(h.lines.iter().copied());
        cursor = h.end;
    }
    out.extend(base[cursor..ce].iter().copied());
    out
}

/// Classic diff3: diffs base->ours and base->theirs into hunks, groups hunks
/// that overlap (or touch at an insertion point) into clusters, and resolves
/// every cluster independently:
/// * only one side changed it -> take that side,
/// * both sides produced identical text -> take it,
/// * otherwise -> `Err(())` (conflict).
///
/// Changes in different clusters never interact, so edits to different lines
/// merge cleanly. Adjacent non-empty changes (touching but not overlapping)
/// also merge.
#[allow(clippy::result_unit_err)]
pub fn diff3(base: &str, ours: &str, theirs: &str) -> Result<String, ()> {
    if ours == theirs || theirs == base {
        return Ok(ours.to_string());
    }
    if ours == base {
        return Ok(theirs.to_string());
    }
    // `last` and `last\n` must be the same line: merge with terminated lines and
    // restore the trailing newline from the sides afterwards (ours wins on a tie).
    let terminated = |s: &str| {
        if s.is_empty() || s.ends_with('\n') {
            s.to_string()
        } else {
            format!("{s}\n")
        }
    };
    let (nb, no, nt) = (terminated(base), terminated(ours), terminated(theirs));
    let mut merged = diff3_terminated(&nb, &no, &nt)?;
    let reference = if ours.is_empty() { theirs } else { ours };
    if !reference.ends_with('\n') && merged.ends_with('\n') {
        merged.pop();
    }
    Ok(merged)
}

fn diff3_terminated(base: &str, ours: &str, theirs: &str) -> Result<String, ()> {
    if ours == theirs || theirs == base {
        return Ok(ours.to_string());
    }
    if ours == base {
        return Ok(theirs.to_string());
    }
    let b: Vec<&str> = base.split_inclusive('\n').collect();
    let o: Vec<&str> = ours.split_inclusive('\n').collect();
    let t: Vec<&str> = theirs.split_inclusive('\n').collect();

    let mut hunks = hunks_of(&b, &o, true);
    hunks.extend(hunks_of(&b, &t, false));
    hunks.sort_by_key(|h| (h.start, h.end));

    let mut out = String::new();
    let mut pos = 0;
    let mut i = 0;
    while i < hunks.len() {
        // Grow a cluster [cs, ce) of mutually overlapping hunks.
        let cs = hunks[i].start;
        let mut ce = hunks[i].end;
        let mut last_empty = hunks[i].is_insertion();
        let mut j = i + 1;
        while j < hunks.len() {
            let h = &hunks[j];
            let joins = h.start < ce || (h.start == ce && (h.is_insertion() || last_empty));
            if !joins {
                break;
            }
            ce = ce.max(h.end);
            last_empty = h.is_insertion();
            j += 1;
        }
        let cluster = &hunks[i..j];
        out.extend(b[pos..cs].iter().copied());

        let ours_h: Vec<&Hunk> = cluster.iter().filter(|h| h.ours).collect();
        let theirs_h: Vec<&Hunk> = cluster.iter().filter(|h| !h.ours).collect();
        let resolved = if theirs_h.is_empty() {
            apply(&b, cs, ce, &ours_h)
        } else if ours_h.is_empty() {
            apply(&b, cs, ce, &theirs_h)
        } else {
            let (ot, tt) = (apply(&b, cs, ce, &ours_h), apply(&b, cs, ce, &theirs_h));
            if ot != tt {
                return Err(());
            }
            ot
        };
        out.push_str(&resolved);
        pos = ce;
        i = j;
    }
    out.extend(b[pos..].iter().copied());
    Ok(out)
}

/// Renders a git-style conflict block (no trailing newline).
///
/// `indent` is prepended to the first line of each section (the member's own
/// later lines already carry their indentation). The base section is omitted
/// when there is no base; an empty side (deleted member) prints no content line.
pub fn render_conflict(indent: &str, ours: &str, base: Option<&str>, theirs: &str) -> String {
    let crlf = ours.contains("\r\n")
        || theirs.contains("\r\n")
        || base.is_some_and(|b| b.contains("\r\n"));
    render_conflict_eol(if crlf { "\r\n" } else { "\n" }, indent, ours, base, theirs)
}

/// Like [`render_conflict`] with an explicit line ending for markers and joins.
pub fn render_conflict_eol(
    eol: &str,
    indent: &str,
    ours: &str,
    base: Option<&str>,
    theirs: &str,
) -> String {
    let mut out = format!("<<<<<<< ours{eol}");
    let section = |out: &mut String, text: &str| {
        if !text.is_empty() {
            out.push_str(indent);
            out.push_str(text);
            out.push_str(eol);
        }
    };
    section(&mut out, ours);
    if let Some(b) = base {
        out.push_str("||||||| base");
        out.push_str(eol);
        section(&mut out, b);
    }
    out.push_str("=======");
    out.push_str(eol);
    section(&mut out, theirs);
    out.push_str(">>>>>>> theirs");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disjoint_changes_merge() {
        let base = "a\nb\nc\nd\ne\n";
        let ours = "A\nb\nc\nd\ne\n";
        let theirs = "a\nb\nc\nd\nE\n";
        assert_eq!(diff3(base, ours, theirs), Ok("A\nb\nc\nd\nE\n".to_string()));
    }

    #[test]
    fn identical_changes_merge() {
        let base = "a\nb\nc\n";
        let both = "a\nX\nc\n";
        assert_eq!(diff3(base, both, both), Ok(both.to_string()));
    }

    #[test]
    fn overlapping_different_changes_conflict() {
        assert_eq!(diff3("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n"), Err(()));
    }

    #[test]
    fn insertions_at_different_places_merge() {
        let base = "a\nb\nc\nd\n";
        let ours = "a\nX\nb\nc\nd\n";
        let theirs = "a\nb\nc\nY\nd\n";
        assert_eq!(diff3(base, ours, theirs), Ok("a\nX\nb\nc\nY\nd\n".to_string()));
    }

    #[test]
    fn insertions_at_same_place_conflict() {
        assert_eq!(diff3("a\nb\n", "a\nX\nb\n", "a\nY\nb\n"), Err(()));
    }

    #[test]
    fn one_side_deletes_other_edits_elsewhere() {
        let base = "a\nb\nc\nd\n";
        let ours = "a\nc\nd\n"; // deletes b
        let theirs = "a\nb\nc\nD\n"; // edits d
        assert_eq!(diff3(base, ours, theirs), Ok("a\nc\nD\n".to_string()));
    }

    #[test]
    fn delete_vs_edit_of_same_line_conflicts() {
        assert_eq!(diff3("a\nb\nc\n", "a\nc\n", "a\nB\nc\n"), Err(()));
    }

    #[test]
    fn unchanged_side_takes_other() {
        assert_eq!(diff3("a\n", "a\n", "a\nb\n"), Ok("a\nb\n".to_string()));
    }

    #[test]
    fn missing_trailing_newline_is_normalised() {
        // theirs appends a line to a base without trailing newline; ours edits the first line.
        assert_eq!(diff3("a\nlast", "A\nlast", "a\nlast\nmore"), Ok("A\nlast\nmore".to_string()));
        // same last line with / without newline must not clash
        assert_eq!(diff3("a\nlast", "a\nlast\n", "a\nlast"), Ok("a\nlast\n".to_string()));
        assert_eq!(diff3("a\nlast\n", "A\nlast", "a\nlast\n"), Ok("A\nlast".to_string()));
        assert_eq!(diff3("a\nlast\n", "A\nlast\n", "a\nlast"), Ok("A\nlast\n".to_string()));
        // sides disagree about the trailing newline: ours wins
        assert_eq!(diff3("a\nb\n", "A\nb", "a\nB\n"), Ok("A\nB".to_string()));
    }

    #[test]
    fn conflict_block_layout() {
        let s = render_conflict("  ", "o", Some("b"), "t");
        assert_eq!(s, "<<<<<<< ours\n  o\n||||||| base\n  b\n=======\n  t\n>>>>>>> theirs");
        let s = render_conflict("", "o", None, "");
        assert_eq!(s, "<<<<<<< ours\no\n=======\n>>>>>>> theirs");
    }

    #[test]
    fn conflict_block_crlf() {
        let s = render_conflict("", "o1\r\no2", Some("b"), "t");
        assert_eq!(
            s,
            "<<<<<<< ours\r\no1\r\no2\r\n||||||| base\r\nb\r\n=======\r\nt\r\n>>>>>>> theirs"
        );
    }
}
