//! Member alignment: deciding which members of base / ours / theirs are "the same".
//!
//! The syntax layer gives every member a `key`. Most keys are stable names
//! (`function_item:foo`), but two kinds of keys are fragile:
//!
//! * **ordinal keys** (`expression_statement#3`) number unnamed siblings and
//!   shift whenever a sibling is inserted before them;
//! * **import keys** contain the full import text, so *editing* an import looks
//!   like "delete one import + add another".
//!
//! [`align`] rewrites the keys (without touching the members) so that the
//! merger's plain "same key = same member" matching does the right thing.
//! Ours is the *pivot*: base and theirs are aligned to ours' keys.

use crate::languages::Language;
use crate::syntax::Member;
use std::collections::{HashMap, HashSet};

/// Per-version key lists, parallel to the member slices they were computed from.
pub struct AlignedKeys {
    pub base: Option<Vec<String>>,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
}

/// True for `kind#n` keys (a named key has `:` right after the kind).
fn is_ordinal(m: &Member) -> bool {
    m.key.strip_prefix(m.kind.as_str()).is_some_and(|rest| rest.starts_with('#'))
}

pub fn align(
    base: Option<&[Member]>,
    ours: &[Member],
    theirs: &[Member],
    lang: Language,
) -> AlignedKeys {
    let mut ours_keys: Vec<String> = ours.iter().map(|m| m.key.clone()).collect();
    let mut base_keys = base.map(|b| align_ordinals(ours, b));
    let mut theirs_keys = align_ordinals(ours, theirs);
    if let (Some(b), Some(bk)) = (base, base_keys.as_ref()) {
        pair_edited_imports(lang, b, bk, ours, &mut ours_keys, theirs, &mut theirs_keys);
    }
    AlignedKeys { base: base_keys.take(), ours: ours_keys, theirs: theirs_keys }
}

/// Heuristic for shifting ordinal keys. Returns the keys of `other` re-expressed
/// in the key space of `reference`:
///
/// 1. an ordinal member whose fingerprint (and kind) occurs exactly once among
///    the ordinal members on each side is the *same* member -> it takes the
///    reference's key, whatever its own ordinal was;
/// 2. a remaining ordinal member keeps its key if the reference has an
///    unclaimed ordinal member with that key (an edited statement at the same
///    ordinal position), otherwise a claimed key is made unique with a `!`
///    suffix so it cannot match anything by accident.
fn align_ordinals(reference: &[Member], other: &[Member]) -> Vec<String> {
    let mut keys: Vec<String> = other.iter().map(|m| m.key.clone()).collect();
    let ref_ord: Vec<&Member> = reference.iter().filter(|m| is_ordinal(m)).collect();
    let oth_ord: Vec<usize> = (0..other.len()).filter(|&i| is_ordinal(&other[i])).collect();

    // (kind, fingerprint) -> number of ordinal members / first key, per side.
    let mut ref_count: HashMap<(&str, &str), (usize, &str)> = HashMap::new();
    for r in &ref_ord {
        ref_count
            .entry((r.kind.as_str(), r.fingerprint.as_str()))
            .and_modify(|e| e.0 += 1)
            .or_insert((1, r.key.as_str()));
    }
    let mut oth_count: HashMap<(&str, &str), usize> = HashMap::new();
    for &j in &oth_ord {
        *oth_count.entry((other[j].kind.as_str(), other[j].fingerprint.as_str())).or_insert(0) += 1;
    }
    let ref_keys: HashSet<&str> = ref_ord.iter().map(|r| r.key.as_str()).collect();

    let mut claimed: HashSet<String> = HashSet::new();
    let mut unmatched = Vec::new();
    for &i in &oth_ord {
        let id = (other[i].kind.as_str(), other[i].fingerprint.as_str());
        match (ref_count.get(&id), oth_count.get(&id)) {
            (Some(&(1, ref_key)), Some(&1)) => {
                keys[i] = ref_key.to_string();
                claimed.insert(keys[i].clone());
            }
            _ => unmatched.push(i),
        }
    }
    for i in unmatched {
        let key = &other[i].key;
        let exists = ref_keys.contains(key.as_str());
        if exists && !claimed.insert(key.clone()) {
            keys[i] = format!("{key}!");
        }
    }
    keys
}

/// Similarity signature of an import: the text with brace contents removed and,
/// for brace-less imports, without the final path segment. `use a::{b, c};` and
/// `use a::{b, c, d};` share `use a::{}`; `use a::b::C;` and `use a::b::D;` share
/// `use a::b::`; `use a::X;` and `use z::Y;` share nothing.
fn import_signature(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '{' => {
                if depth == 0 {
                    out.push_str("{}");
                }
                depth += 1;
            }
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    let out = out.trim().trim_end_matches(';').trim_end().to_string();
    if out.contains("{}") {
        return out;
    }
    match out.rfind([':', '/', '.', ' ']) {
        Some(i) => out[..=i].to_string(),
        None => out,
    }
}

/// Edited imports: base `use a::{b,c};` became `use a::{b,c,d};` on one side and
/// `use a::{b,c,e};` on the other. Keyed by full text that is "removed on both
/// sides + two different additions", which would silently produce two competing
/// imports. A removed import is paired with the import added only by ours and the
/// one added only by theirs, and all three get the same key, so the merger sees a
/// both-modified member and reports a conflict instead of duplicating.
///
/// Pairing is by similarity ([`import_signature`]) and only when it is unambiguous:
/// exactly one removed, one ours-new and one theirs-new import share a signature.
/// Unrelated additions (e.g. both sides dropped an import and each added a different
/// one from elsewhere) are never paired, and never by position.
fn pair_edited_imports(
    lang: Language,
    base: &[Member],
    base_keys: &[String],
    ours: &[Member],
    ours_keys: &mut [String],
    theirs: &[Member],
    theirs_keys: &mut [String],
) {
    let is_import = |m: &Member| lang.import_kinds().contains(&m.kind.as_str());
    let set = |keys: &[String]| keys.iter().cloned().collect::<HashSet<String>>();
    let (bs, os, ts) = (set(base_keys), set(ours_keys), set(theirs_keys));

    let removed: Vec<usize> = (0..base.len())
        .filter(|&i| is_import(&base[i]) && !os.contains(&base_keys[i]) && !ts.contains(&base_keys[i]))
        .collect();
    let ours_new: Vec<usize> = (0..ours.len())
        .filter(|&i| is_import(&ours[i]) && !bs.contains(&ours_keys[i]) && !ts.contains(&ours_keys[i]))
        .collect();
    let theirs_new: Vec<usize> = (0..theirs.len())
        .filter(|&i| is_import(&theirs[i]) && !bs.contains(&theirs_keys[i]) && !os.contains(&theirs_keys[i]))
        .collect();

    let sigs = |ms: &[Member], idx: &[usize]| -> Vec<String> {
        idx.iter().map(|&i| import_signature(&ms[i].text)).collect()
    };
    let (rs, osg, tsg) = (sigs(base, &removed), sigs(ours, &ours_new), sigs(theirs, &theirs_new));
    let count = |v: &[String], s: &str| v.iter().filter(|x| x.as_str() == s).count();

    for (ri, sig) in rs.iter().enumerate() {
        if count(&rs, sig) != 1 || count(&osg, sig) != 1 || count(&tsg, sig) != 1 {
            continue;
        }
        let (Some(oi), Some(ti)) = (osg.iter().position(|x| x == sig), tsg.iter().position(|x| x == sig)) else {
            continue;
        };
        ours_keys[ours_new[oi]] = base_keys[removed[ri]].clone();
        theirs_keys[theirs_new[ti]] = base_keys[removed[ri]].clone();
    }
}
