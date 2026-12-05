//! Structural 3-way merge over the member trees produced by [`crate::syntax`].
//!
//! See `merge_container` for the algorithm; the decision table per member key is
//! implemented in `merge_member`.

use crate::align::align;
use crate::languages::Language;
use crate::syntax::{has_errors, parse, Container, ContainerMember, Member, SyntaxDoc};
use crate::textmerge::{diff3, render_conflict, render_conflict_eol};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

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

type ParseHandle<'scope> = std::io::Result<std::thread::ScopedJoinHandle<'scope, Result<SyntaxDoc, MergeOutcome>>>;

/// Parses one version on its own thread with a large stack (deep nesting).
fn spawn_parse<'scope, 'env>(
    scope: &'scope std::thread::Scope<'scope, 'env>,
    src: &'env str,
    lang: Language,
    role: &'static str,
) -> ParseHandle<'scope> {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn_scoped(scope, move || parse_side(src, lang, role))
}

fn join_parse(h: ParseHandle<'_>) -> Result<SyntaxDoc, MergeOutcome> {
    match h {
        Ok(h) => h
            .join()
            .unwrap_or_else(|_| Err(MergeOutcome::Unsupported("parse thread panicked".into()))),
        Err(e) => Err(MergeOutcome::Unsupported(format!("cannot start parse thread: {e}"))),
    }
}

/// Top level of the structural merge: parse -> merge root container -> verify.
fn merge_structural(base: Option<&str>, ours: &str, theirs: &str, lang: Language) -> MergeOutcome {
    // Parse the three versions in parallel; each parse gets its own large stack.
    let docs = std::thread::scope(|scope| {
        let hb = base.map(|b| spawn_parse(scope, b, lang, "base"));
        let ho = spawn_parse(scope, ours, lang, "ours");
        let ht = spawn_parse(scope, theirs, lang, "theirs");
        let b = hb.map(join_parse).transpose();
        let o = join_parse(ho);
        let t = join_parse(ht);
        Ok::<_, MergeOutcome>((b?, o?, t?))
    });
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
    /// key -> index of its first occurrence in `keys`.
    index: HashMap<&'a str, usize>,
}

impl<'a> Side<'a> {
    fn new(c: &'a Container, keys: &'a [String]) -> Self {
        let mut index = HashMap::with_capacity(keys.len());
        for (i, k) in keys.iter().enumerate() {
            index.entry(k.as_str()).or_insert(i);
        }
        Side { c, keys, index }
    }

    fn index_of(&self, key: &str) -> Option<usize> {
        self.index.get(key).copied()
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
/// 3. *Order*: ours' order is the skeleton; a member only present in theirs is
///    anchored after the nearest preceding theirs-member X that is in the output
///    (or at the start) and placed after X *and after any ours-only members
///    immediately following X*. So when both sides append at the end, ours'
///    additions come first, then theirs'.
/// 4. *Assemble*: re-join members with separators (`gap_overrides` for gaps where
///    one side edited the text and the other inserted members, else `pick_separator`).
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
    let b_side = base.and_then(|c| keys.base.as_deref().map(|k| Side::new(c, k)));
    let o_side = Side::new(ours, &keys.ours);
    let t_side = Side::new(theirs, &keys.theirs);

    // 2. decide (+ 3. order: ours skeleton first)
    let decide = |key: &str, ctx: &mut Ctx| {
        let (b, o, t) = (
            b_side.as_ref().and_then(|s| s.member(key)),
            o_side.member(key),
            t_side.member(key),
        );
        merge_member(key, b, o, t, path, ctx)
    };
    // Items live in an arena threaded by a singly linked list so that theirs-only
    // members are inserted in O(1). Handle 0 is the list head, node `i` has handle
    // `i + 1`; a link of 0 means "end of list".
    let mut nodes: Vec<Item> = Vec::new();
    let mut link: Vec<usize> = vec![0];
    let mut handle_of: HashMap<&str, usize> = HashMap::new();
    let mut tail = 0usize;
    for (i, key) in keys.ours.iter().enumerate() {
        if let Some(piece) = decide(key, ctx) {
            nodes.push(Item { key: key.clone(), piece, own_sep: ours.separators[i].clone() });
            let h = nodes.len();
            link.push(0);
            link[tail] = h;
            tail = h;
            handle_of.entry(key.as_str()).or_insert(h);
        }
    }
    // theirs-only members: inserted after their nearest surviving predecessor.
    let mut anchor: Option<&str> = None;
    for (i, key) in keys.theirs.iter().enumerate() {
        if o_side.index_of(key).is_some() {
            if handle_of.contains_key(key.as_str()) {
                anchor = Some(key.as_str());
            }
            continue;
        }
        if let Some(piece) = decide(key, ctx) {
            let mut pred = anchor.and_then(|a| handle_of.get(a).copied()).unwrap_or(0);
            // Skip ours-only members that directly follow the anchor.
            let mut at = link[pred];
            while at != 0 && t_side.index_of(&nodes[at - 1].key).is_none() {
                pred = at;
                at = link[at];
            }
            nodes.push(Item { key: key.clone(), piece, own_sep: theirs.separators[i].clone() });
            let h = nodes.len();
            link.push(at);
            link[pred] = h;
            handle_of.entry(key.as_str()).or_insert(h);
            anchor = Some(key.as_str());
        }
    }
    let items: Vec<Item> = {
        let mut order = Vec::with_capacity(nodes.len());
        let mut h = link[0];
        while h != 0 {
            order.push(h - 1);
            h = link[h];
        }
        let mut slots: Vec<Option<Item>> = nodes.into_iter().map(Some).collect();
        order.into_iter().filter_map(|i| slots[i].take()).collect()
    };

    // 4. assemble
    let overrides = gap_overrides(&items, [b_side.as_ref(), Some(&o_side), Some(&t_side)]);
    let mut out = String::new();
    for i in 0..=items.len() {
        let prev = i.checked_sub(1).map(|p| items[p].key.as_str());
        let next = items.get(i).map(|it| it.key.as_str());
        let fallback = match items.get(i) {
            Some(it) => it.own_sep.as_str(),
            None => ours.separators.last().map(String::as_str).unwrap_or(""),
        };
        let sep = match overrides.get(&i) {
            Some(sep) => sep.clone(),
            None => pick_separator(prev, next, [b_side.as_ref(), Some(&o_side), Some(&t_side)], fallback)?,
        };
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
                let crlf = sep.contains("\r\n") || ours.contains("\r\n");
                let eol = if crlf { "\r\n" } else { "\n" };
                out.push_str(&render_conflict_eol(eol, indent, ours, base.as_deref(), theirs));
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
/// ours' text if both are pure whitespace, else a line diff3 of the three texts,
/// else `None` (we must not silently drop a comment or punctuation, so the
/// container becomes a conflict).
/// If the pair is not adjacent in some versions (a member was inserted/removed
/// there), ours' separator wins when ours has it, then theirs', and finally
/// `fallback` (the separator that preceded `next` on its own side). Gaps where
/// one side *edited* the text and the other inserted members are handled before
/// by [`gap_overrides`], so that no side's edit is lost.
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
                return diff3(b, o, t).ok();
            }
        }
        (_, Some(o), _) => o,
        (_, None, Some(t)) => t,
        _ => fallback,
    };
    Some(picked.to_string())
}

/// Gap texts for output gaps where one side edited the separator text between two
/// base members P and Q (adjacent in base) while the other side inserted members
/// between them. `pick_separator` would only see the inserting side adjacent to
/// the new members and drop the edit. Here the edited text is kept right after P
/// and the inserter's first separator follows it (one newline is shared so the
/// blank-line layout does not grow). Keyed by the index of the gap in the output
/// (the gap before `items[i]`).
fn gap_overrides(items: &[Item], [b, o, t]: [Option<&Side>; 3]) -> HashMap<usize, String> {
    let mut map = HashMap::new();
    let Some(b) = b else { return map };
    let in_base = |it: &Item| b.index_of(&it.key).is_some();
    let mut i = 0;
    while i < items.len() {
        if in_base(&items[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < items.len() && !in_base(&items[i]) {
            i += 1;
        }
        let p = start.checked_sub(1).map(|k| items[k].key.as_str());
        let q = items.get(i).map(|it| it.key.as_str());
        let Some(base_gap) = b.separator_between(p, q) else { continue };
        let (Some(oc), Some(tc)) = (chain(o, p, q), chain(t, p, q)) else { continue };
        // Exactly one side inserted members; the other one kept a single (maybe edited) gap.
        let (inserter, edited) = match (oc.len(), tc.len()) {
            (n, 1) if n > 1 => (oc, tc),
            (1, n) if n > 1 => (tc, oc),
            _ => continue,
        };
        if edited[0] != base_gap {
            map.insert(start, join_gap(edited[0], inserter[0]));
        }
    }
    map
}

/// The separators of `side` from `prev` to `next`, when only members unknown to
/// the base lie between them (one slot per gap: `n + 1` slots for `n` members).
fn chain<'a>(side: Option<&Side<'a>>, prev: Option<&str>, next: Option<&str>) -> Option<Vec<&'a str>> {
    let side = side?;
    let pi: isize = match prev {
        None => -1,
        Some(k) => side.index_of(k)? as isize,
    };
    let ni = match next {
        None => side.keys.len(),
        Some(k) => side.index_of(k)?,
    };
    if (ni as isize) <= pi {
        return None;
    }
    let first = (pi + 1) as usize;
    Some(side.c.separators[first..=ni].iter().map(String::as_str).collect())
}

/// `edited + inserted`, sharing one newline when both sides of the join have it.
fn join_gap(edited: &str, inserted: &str) -> String {
    match (edited.ends_with('\n'), inserted.strip_prefix('\n')) {
        (true, Some(rest)) => format!("{edited}{rest}"),
        _ => format!("{edited}{inserted}"),
    }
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
    let eol = if ours.contains("\r\n") { "\r\n" } else { "\n" };
    let trim = |s: &str| s.trim_end_matches(['\n', '\r']).to_string();
    let rendered = render_conflict_eol(eol, "", &trim(ours), base.map(trim).as_deref(), &trim(theirs));
    MergeOutcome::Conflict {
        merged_with_markers: rendered + eol,
        ours: ours.to_string(),
        theirs: theirs.to_string(),
        base: base.map(str::to_string),
        reason,
    }
}

/// Indentation unit of the first indented line (a tab or N spaces); 2 spaces by default.
fn detect_json_indent(src: &str) -> Vec<u8> {
    for line in src.lines() {
        if line.starts_with('\t') {
            return b"\t".to_vec();
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if n > 0 && n < line.len() {
            return vec![b' '; n];
        }
    }
    b"  ".to_vec()
}

/// Serializes `value` with ours' indentation, line ending and trailing newline.
fn format_json_like(value: &Value, ours: &str) -> Option<String> {
    use serde::Serialize;
    let indent = detect_json_indent(ours);
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(&indent);
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    value.serialize(&mut ser).ok()?;
    let mut text = String::from_utf8(buf).ok()?;
    if ours.ends_with('\n') {
        text.push('\n');
    }
    if ours.contains("\r\n") {
        text = text.replace('\n', "\r\n");
    }
    Some(text)
}

fn merge_json(base: Option<&str>, ours: &str, theirs: &str) -> MergeOutcome {
    let parse_json = |src: &str, role: &str| {
        serde_json::from_str::<Value>(src)
            .map_err(|e| MergeOutcome::Unsupported(format!("Failed to parse JSON in {role}: {e}")))
    };
    let parsed_ours = match parse_json(ours, "ours") {
        Ok(v) => v,
        Err(o) => return o,
    };
    let parsed_theirs = match parse_json(theirs, "theirs") {
        Ok(v) => v,
        Err(o) => return o,
    };
    let parsed_base = match base {
        Some(b) => match parse_json(b, "base") {
            Ok(v) => Some(v),
            Err(o) => return o,
        },
        None => None,
    };

    match merge_json_values(parsed_base.as_ref(), &parsed_ours, &parsed_theirs) {
        Ok(merged_val) => match format_json_like(&merged_val, ours) {
            Some(text) => MergeOutcome::Resolved(text),
            None => MergeOutcome::Unsupported("cannot serialize merged JSON".into()),
        },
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
            // Ours' key order first, then new theirs keys, then base-only keys.
            let mut all_keys: Vec<String> = ours_map.keys().cloned().collect();
            let mut seen: HashSet<String> = all_keys.iter().cloned().collect();
            let extra = theirs_map.keys().chain(base_map.iter().flat_map(|bm| bm.keys()));
            for k in extra {
                if seen.insert(k.clone()) {
                    all_keys.push(k.clone());
                }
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
