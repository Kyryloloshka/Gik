use super::*;

fn merge_text(base: &str, ours: &str, theirs: &str) -> MergeResult {
    let strategy = TextMergeStrategy;
    strategy.merge(Some(base.as_bytes()), ours.as_bytes(), theirs.as_bytes())
}

#[test]
fn test_merge_no_conflict_different_methods() {
    let base = "fn one() {}\nfn two() {}\nfn three() {}\n";
    let ours = "fn one() { println!(\"1\"); }\nfn two() {}\nfn three() {}\n";
    let theirs = "fn one() {}\nfn two() {}\nfn three() { println!(\"3\"); }\n";

    let expected = "fn one() { println!(\"1\"); }\nfn two() {}\nfn three() { println!(\"3\"); }\n";

    match merge_text(base, ours, theirs) {
        MergeResult::Resolved(content) => {
            assert_eq!(String::from_utf8(content).unwrap(), expected);
        }
        _ => panic!("Expected Resolved, got Conflict"),
    }
}

#[test]
fn test_merge_conflict_same_line() {
    let base = "fn one() {}\n";
    let ours = "fn one() { println!(\"ours\"); }\n";
    let theirs = "fn one() { println!(\"theirs\"); }\n";

    match merge_text(base, ours, theirs) {
        MergeResult::Conflict {
            base: b,
            ours: o,
            theirs: t,
        } => {
            assert_eq!(b.unwrap(), base.as_bytes());
            assert_eq!(o, ours.as_bytes());
            assert_eq!(t, theirs.as_bytes());
        }
        _ => panic!("Expected Conflict"),
    }
}

#[test]
fn test_merge_identical_changes() {
    let base = "fn one() {}\n";
    let ours = "fn one() { println!(\"same\"); }\n";
    let theirs = "fn one() { println!(\"same\"); }\n";

    match merge_text(base, ours, theirs) {
        MergeResult::Resolved(content) => {
            assert_eq!(String::from_utf8(content).unwrap(), ours);
        }
        _ => panic!("Expected Resolved"),
    }
}

#[test]
fn test_merge_one_side_deleted_other_kept() {
    let base = "line1\nline2\nline3\n";
    let ours = "line1\nline3\n";
    let theirs = "line1\nline2\nline3\n";

    match merge_text(base, ours, theirs) {
        MergeResult::Resolved(content) => {
            assert_eq!(String::from_utf8(content).unwrap(), ours);
        }
        _ => panic!("Expected Resolved"),
    }
}

#[test]
fn test_merge_conflict_delete_vs_modify() {
    let base = "line1\nline2\nline3\n";
    let ours = "line1\nline3\n";
    let theirs = "line1\nline2_modified\nline3\n";

    match merge_text(base, ours, theirs) {
        MergeResult::Conflict { .. } => {}
        _ => panic!("Expected Conflict"),
    }
}

#[test]
fn test_merge_binary_both_changed_is_conflict() {
    let strategy = TextMergeStrategy;
    let base: &[u8] = &[0x89, b'P', b'N', b'G', 0xff, 0x00];
    let ours: &[u8] = &[0x89, b'P', b'N', b'G', 0xfe, 0x01];
    let theirs: &[u8] = &[0x89, b'P', b'N', b'G', 0xfd, 0x02];
    match strategy.merge(Some(base), ours, theirs) {
        MergeResult::Conflict { ours: o, theirs: t, .. } => {
            assert_eq!(o, ours);
            assert_eq!(t, theirs);
        }
        MergeResult::Resolved(_) => panic!("binary change on both sides must not resolve silently"),
    }
}

#[test]
fn test_merge_binary_one_side_changed_takes_it() {
    let strategy = TextMergeStrategy;
    let base: &[u8] = &[0xff, 0x00, 0x01];
    let theirs: &[u8] = &[0xff, 0x00, 0x02];
    match strategy.merge(Some(base), base, theirs) {
        MergeResult::Resolved(c) => assert_eq!(c, theirs),
        _ => panic!("expected theirs"),
    }
}
