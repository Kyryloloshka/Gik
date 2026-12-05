//! Structural 3-way merge over the member trees produced by [`crate::syntax`].
//!
//! See `merge_container` for the algorithm; the decision table per member key is
//! implemented in `merge_member`.

use crate::align::align;
use crate::languages::Language;
use crate::syntax::{has_errors, parse, Container, ContainerMember, Member, SyntaxDoc};
use crate::textmerge::{diff3, render_conflict};
use serde_json::Value;
use std::collections::HashSet;

/// Result of a 3-way merge.
#[derive(Debug, Clone)]
pub enum MergeOutcome {
    /// Clean merge.
    Resolved(String),
    /// Some members could not be merged. `merged_with_markers` is the file in
    /// which every non-conflicting member is merged and each conflicting member
    /// is wrapped in git-style conflict markers.
    Conflict {
        merged_with_markers: String,
        ours: String,
        theirs: String,
        base: Option<String>,
        reason: String,
    },
    /// The AST merge cannot handle this input (syntax errors, no grammar, ...);
    /// the caller should fall back to a line-based merge.
    Unsupported(String),
}

/// Merges three versions of a source file structurally.
///
/// Parsing and merging run on a thread with a large stack so that pathological
/// (deeply nested) inputs cannot overflow the small default stack.
pub fn merge_3way(base: Option<&str>, ours: &str, theirs: &str, lang: Language) -> MergeOutcome {
    if lang == Language::Json {
        return merge_json(base, ours, theirs);
    }
    std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, || merge_structural(base, ours, theirs, lang));
        match spawned {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|_| MergeOutcome::Unsupported("merge thread panicked".into())),
            Err(e) => MergeOutcome::Unsupported(format!("cannot start merge thread: {e}")),
        }
    })
}

fn parse_side(src: &str, lang: Language, role: &str) -> Result<SyntaxDoc, MergeOutcome> {
    parse(src, lang).map_err(|e| MergeOutcome::Unsupported(format!("{role}: {e}")))
}

/// Top level of the structural merge: parse -> merge root container -> verify.
fn merge_structural(base: Option<&str>, ours: &str, theirs: &str, lang: Language) -> MergeOutcome {
    let docs = (|| {
        let b = base.map(|b| parse_side(b, lang, "base")).transpose()?;
        Ok((b, parse_side(ours, lang, "ours")?, parse_side(theirs, lang, "theirs")?))
    })();
    let (base_doc, ours_doc, theirs_doc) = match docs {
        Ok(d) => d,
        Err(outcome) => return outcome,
    };

    let mut ctx = Ctx { lang, conflicts: Vec::new() };
    let merged = merge_container(
        base_doc.as_ref().map(|d| &d.root),
        &ours_doc.root,
        &theirs_doc.root,
        "",
        &mut ctx,
    );
    let conflict = |merged_with_markers: String, reason: String| MergeOutcome::Conflict {
        merged_with_markers,
        ours: ours.to_string(),
        theirs: theirs.to_string(),
        base: base.map(str::to_string),
        reason,
    };
    match merged {
        Some(text) if ctx.conflicts.is_empty() => {
            if has_errors(&text, lang) {
                MergeOutcome::Unsupported("merged result does not parse".into())
            } else {
                MergeOutcome::Resolved(text)
            }
        }
        Some(text) => conflict(text, ctx.conflicts.join("; ")),
        None => {
            // Separator conflict at file level: nothing finer-grained to offer.
            let whole = render_conflict("", ours, base, theirs);
            conflict(whole, "conflict in <file>: text between members changed differently".into())
        }
    }
}

/// Shared state of one merge run.
struct Ctx {
    lang: Language,
    /// One human-readable line per conflicting member.
    conflicts: Vec<String>,
}

/// What a key resolved to.
enum Piece {
    Text(String),
    /// Unresolved member; rendered with conflict markers when assembled.
    Conflict { ours: String, base: Option<String>, theirs: String },
}

/// A member of the merged container together with layout information.
struct Item {
    key: String,
    piece: Piece,
    /// Separator that preceded this member on the side it came from (ours first).
    own_sep: String,
}

/// One version of a container with its aligned keys (see [`crate::align`]).
struct Side<'a> {
    c: &'a Container,
    keys: &'a [String],
}

impl<'a> Side<'a> {
    fn index_of(&self, key: &str) -> Option<usize> {
        self.keys.iter().position(|k| k == key)
    }

    fn member(&self, key: &str) -> Option<&'a Member> {
        self.index_of(key).map(|i| &self.c.members[i])
    }

    /// The separator between members `prev` and `next` (None = container
    /// start/end) if they are adjacent in this version.
    fn separator_between(&self, prev: Option<&str>, next: Option<&str>) -> Option<&'a str> {
        let pi: isize = match prev {
            None => -1,
            Some(k) => self.index_of(k)? as isize,
        };
        let ni = match next {
            None => self.keys.len(),
            Some(k) => self.index_of(k)?,
        };
        (ni as isize == pi + 1).then(|| self.c.separators[ni].as_str())
    }
}

/// 3-way merge of one container (file root or class/impl body).
///
/// 1. *Match*: [`align`] gives every member of the three versions a key; equal
///    key = same member.
/// 2. *Decide*: for each key `merge_member` applies the decision table
///    (unchanged side -> take the other, both changed -> recurse / diff3 / conflict).
/// 3. *Order*: ours' order is the skeleton; members only present in theirs are
///    inserted right after the nearest preceding theirs-member that is in the
///    output (or at the start).
/// 4. *Assemble*: re-join members with separators (`pick_separator`).
///
/// Returns `None` when the text between members was changed incompatibly on
/// both sides; the caller then reports the whole container as one conflict.
fn merge_container(
    base: Option<&Container>,
    ours: &Container,
    theirs: &Container,
    path: &str,
    ctx: &mut Ctx,
) -> Option<String> {
    // 1. match
    let keys = align(base.map(|c| c.members.as_slice()), &ours.members, &theirs.members, ctx.lang);
    let b_side = base.and_then(|c| keys.base.as_deref().map(|k| Side { c, keys: k }));
    let o_side = Side { c: ours, keys: &keys.ours };
    let t_side = Side { c: theirs, keys: &keys.theirs };

    // 2. decide (+ 3. order: ours skeleton first)
    let decide = |key: &str, ctx: &mut Ctx| {
        let (b, o, t) = (
            b_side.as_ref().and_then(|s| s.member(key)),
            o_side.member(key),
            t_side.member(key),
        );
        merge_member(key, b, o, t, path, ctx)
    };
    let mut items: Vec<Item> = Vec::new();
    for (i, key) in keys.ours.iter().enumerate() {
        if let Some(piece) = decide(key, ctx) {
            items.push(Item { key: key.clone(), piece, own_sep: ours.separators[i].clone() });
        }
    }
    // theirs-only members: inserted after their nearest surviving predecessor.
    let mut anchor: Option<String> = None;
    for (i, key) in keys.theirs.iter().enumerate() {
        if o_side.index_of(key).is_some() {
            if items.iter().any(|it| &it.key == key) {
                anchor = Some(key.clone());
            }
            continue;
        }
        if let Some(piece) = decide(key, ctx) {
            let at = anchor
                .as_ref()
                .and_then(|a| items.iter().position(|it| &it.key == a))
                .map_or(0, |p| p + 1);
            items.insert(at, Item { key: key.clone(), piece, own_sep: theirs.separators[i].clone() });
            anchor = Some(key.clone());
        }
    }

    // 4. assemble
    let mut out = String::new();
    for i in 0..=items.len() {
        let prev = i.checked_sub(1).map(|p| items[p].key.as_str());
        let next = items.get(i).map(|it| it.key.as_str());
        let fallback = match items.get(i) {
            Some(it) => it.own_sep.as_str(),
            None => ours.separators.last().map(String::as_str).unwrap_or(""),
        };
        let sep = pick_separator(prev, next, [b_side.as_ref(), Some(&o_side), Some(&t_side)], fallback)?;
        match items.get(i).map(|it| &it.piece) {
            Some(Piece::Text(t)) => {
                out.push_str(&sep);
                out.push_str(t);
            }
            Some(Piece::Conflict { ours, base, theirs }) => {
                // Markers must start at column 0: move the indentation after the
                // last newline of the separator onto the section lines instead.
                let indent_len = match sep.rfind('\n') {
                    Some(nl) if sep[nl + 1..].chars().all(char::is_whitespace) => sep.len() - nl - 1,
                    _ => 0,
                };
                let (head, indent) = sep.split_at(sep.len() - indent_len);
                out.push_str(head);
                out.push_str(&render_conflict(indent, ours, base.as_deref(), theirs));
            }
            None => out.push_str(&sep),
        }
    }
    Some(out)
}

/// Chooses the text between `prev` and `next` in the merged container.
///
/// If the pair is adjacent in all three versions this is a real 3-way pick:
/// unchanged on one side -> the other side's text; both changed differently ->
/// ours' text if both are pure whitespace, else `None` (we must not silently
/// drop a comment or punctuation, so the container becomes a conflict).
/// If the pair is not adjacent in some versions (a member was inserted/removed
/// there), ours' separator wins when ours has it, then theirs', and finally
/// `fallback` (the separator that preceded `next` on its own side).
fn pick_separator(
    prev: Option<&str>,
    next: Option<&str>,
    [b, o, t]: [Option<&Side>; 3],
    fallback: &str,
) -> Option<String> {
    fn sep<'a>(s: Option<&Side<'a>>, p: Option<&str>, n: Option<&str>) -> Option<&'a str> {
        s.and_then(|s| s.separator_between(p, n))
    }
    let (sb, so, st) = (sep(b, prev, next), sep(o, prev, next), sep(t, prev, next));
    let picked = match (sb, so, st) {
        (Some(b), Some(o), Some(t)) => {
            if o == t || t == b {
                o
            } else if o == b {
                t
            } else if o.trim().is_empty() && t.trim().is_empty() {
                o
            } else {
                return None;
            }
        }
        (_, Some(o), _) => o,
        (_, None, Some(t)) => t,
        _ => fallback,
    };
    Some(picked.to_string())
}

/// `path > key`, or just `key` at the top level.
fn join_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path} > {key}")
    }
}

/// Decision table for one key. `None` = the member is deleted in the result.
///
/// | base | ours | theirs | result |
/// |---|---|---|---|
/// | any | o | t, o equals t | o |
/// | b | equals b | t | t (or delete) |
/// | b | o | equals b | o (or delete) |
/// | b | o | t, all differ | containers: recurse; leaves: diff3; else conflict |
/// | - | o | t, differ | like above with empty base (add/add) |
/// | b | absent | t differs from b (or mirrored) | delete/modify conflict |
///
/// "equal" means equal fingerprints, i.e. equal up to formatting.
fn merge_member(
    key: &str,
    b: Option<&Member>,
    o: Option<&Member>,
    t: Option<&Member>,
    path: &str,
    ctx: &mut Ctx,
) -> Option<Piece> {
    let text = |m: &Member| Piece::Text(m.render());
    let same = |x: &Member, y: &Member| x.fingerprint == y.fingerprint;
    let here = join_path(path, key);
    match (b, o, t) {
        (_, None, None) => None,
        (_, Some(o), None) | (_, None, Some(o)) if b.is_none() => Some(text(o)), // plain addition
        (Some(b), Some(o), None) | (Some(b), None, Some(o)) => {
            if same(b, o) {
                None // deleted on one side, untouched on the other
            } else {
                ctx.conflicts.push(format!("conflict in {here}: deleted on one side, modified on the other"));
                let (ours, theirs) = if t.is_none() { (o.render(), String::new()) } else { (String::new(), o.render()) };
                Some(Piece::Conflict { ours, base: Some(b.render()), theirs })
            }
        }
        (_, Some(o), Some(t)) => {
            if same(o, t) {
                return Some(text(o));
            }
            match b {
                Some(b) if same(b, o) => return Some(text(t)),
                Some(b) if same(b, t) => return Some(text(o)),
                _ => {}
            }
            merge_both_modified(&here, b, o, t, ctx)
        }
        _ => None,
    }
}

/// Both sides changed the member differently (or both added different ones).
fn merge_both_modified(here: &str, b: Option<&Member>, o: &Member, t: &Member, ctx: &mut Ctx) -> Option<Piece> {
    // Containers: merge the nested members instead of the text.
    if let (Some(oc), Some(tc)) = (&o.children, &t.children) {
        let bc = b.and_then(|b| b.children.as_deref());
        if b.is_none() || bc.is_some() {
            let mark = ctx.conflicts.len();
            if let Some(text) = merge_container_member(bc, oc, tc, here, ctx) {
                return Some(Piece::Text(text));
            }
            ctx.conflicts.truncate(mark); // fall back to a whole-member conflict
        }
    }
    // Leaves: line-based diff3 on the member text.
    let (bt, ot, tt) = (b.map(Member::render), o.render(), t.render());
    if let Ok(merged) = diff3(bt.as_deref().unwrap_or(""), &ot, &tt) {
        return Some(Piece::Text(merged));
    }
    let why = if b.is_some() { "both modified" } else { "both added with different content" };
    ctx.conflicts.push(format!("conflict in {here}: {why}"));
    Some(Piece::Conflict { ours: ot, base: bt, theirs: tt })
}

/// Merges `head + body + tail` of a container member: head/tail by 3-way text
/// pick (diff3 if both changed), the body recursively.
fn merge_container_member(
    b: Option<&ContainerMember>,
    o: &ContainerMember,
    t: &ContainerMember,
    here: &str,
    ctx: &mut Ctx,
) -> Option<String> {
    let text3 = |b: Option<&str>, o: &str, t: &str| diff3(b.unwrap_or(""), o, t).ok();
    let head = text3(b.map(|b| b.head.as_str()), &o.head, &t.head)?;
    let tail = text3(b.map(|b| b.tail.as_str()), &o.tail, &t.tail)?;
    let body = merge_container(b.map(|b| &b.body), &o.body, &t.body, here, ctx)?;
    Some(format!("{head}{body}{tail}"))
}

fn json_conflict(base: Option<&str>, ours: &str, theirs: &str, reason: String) -> MergeOutcome {
    MergeOutcome::Conflict {
        merged_with_markers: crate::textmerge::render_conflict("", ours.trim_end_matches('\n'), base.map(|b| b.trim_end_matches('\n')), theirs.trim_end_matches('\n')) + "\n",
        ours: ours.to_string(),
        theirs: theirs.to_string(),
        base: base.map(str::to_string),
        reason,
    }
}

fn merge_json(base: Option<&str>, ours: &str, theirs: &str) -> MergeOutcome {
    let parsed_ours: Value = match serde_json::from_str(ours) {
        Ok(v) => v,
        Err(e) => return json_conflict(base, ours, theirs, format!("Failed to parse JSON in ours: {}", e)),
    };
    let parsed_theirs: Value = match serde_json::from_str(theirs) {
        Ok(v) => v,
        Err(e) => return json_conflict(base, ours, theirs, format!("Failed to parse JSON in theirs: {}", e)),
    };
    let parsed_base: Option<Value> = base.and_then(|b| serde_json::from_str(b).ok());

    match merge_json_values(parsed_base.as_ref(), &parsed_ours, &parsed_theirs) {
        Ok(merged_val) => {
            let formatted = serde_json::to_string_pretty(&merged_val).unwrap_or_default() + "\n";
            MergeOutcome::Resolved(formatted)
        }
        Err(conflict_msg) => json_conflict(base, ours, theirs, conflict_msg),
    }
}

fn merge_json_values(base: Option<&Value>, ours: &Value, theirs: &Value) -> Result<Value, String> {
    if ours == theirs {
        return Ok(ours.clone());
    }
    if let Some(b) = base {
        if ours == b {
            return Ok(theirs.clone());
        }
        if theirs == b {
            return Ok(ours.clone());
        }
    }

    match (ours, theirs) {
        (Value::Object(ours_map), Value::Object(theirs_map)) => {
            let base_map = match base {
                Some(Value::Object(bm)) => Some(bm),
                _ => None,
            };

            let mut merged_map = serde_json::Map::new();
            let mut all_keys: HashSet<String> = ours_map.keys().cloned().collect();
            all_keys.extend(theirs_map.keys().cloned());
            if let Some(bm) = base_map {
                all_keys.extend(bm.keys().cloned());
            }

            for key in all_keys {
                let in_base = base_map.and_then(|bm| bm.get(&key));
                let in_ours = ours_map.get(&key);
                let in_theirs = theirs_map.get(&key);

                match (in_base, in_ours, in_theirs) {
                    (Some(b), Some(o), Some(t)) => {
                        let merged_child = merge_json_values(Some(b), o, t)?;
                        merged_map.insert(key, merged_child);
                    }
                    (None, Some(o), Some(t)) => {
                        let merged_child = merge_json_values(None, o, t)?;
                        merged_map.insert(key, merged_child);
                    }
                    (None, Some(o), None) => {
                        merged_map.insert(key, o.clone());
                    }
                    (None, None, Some(t)) => {
                        merged_map.insert(key, t.clone());
                    }
                    (Some(b), Some(o), None) => {
                        if o != b {
                            return Err(format!("JSON key '{}' was modified in one branch and removed in another", key));
                        }
                    }
                    (Some(b), None, Some(t)) => {
                        if t != b {
                            return Err(format!("JSON key '{}' was modified in one branch and removed in another", key));
                        }
                    }
                    _ => {}
                }
            }

            Ok(Value::Object(merged_map))
        }
        _ => Err("Values changed incompatibly in both branches".to_string()),
    }
}
