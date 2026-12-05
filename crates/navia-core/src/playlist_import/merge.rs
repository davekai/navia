//! the three-way merge behind two-way playlist sync. each side is a list of keys (a song as both
//! sides know it), compared with the base stored after the last sync. no transport here: the
//! answer is the merged list and, for each side, the small edits that turn it into that list.

use std::collections::{HashMap, HashSet};

/// one entry: a key and which of that key's copies it is, so duplicates stay apart.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Entry {
    pub key: String,
    pub copy: usize,
}

/// one step, applied in order. indexes are into the list as it is when the step runs, `after` is
/// the entry the new place follows (`None` for the top), for services that place by neighbor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Remove { index: usize, entry: Entry },
    /// `to` is the index once the entry is taken out of `from`.
    Move { from: usize, to: usize, entry: Entry, after: Option<Entry> },
    Insert { index: usize, entry: Entry, after: Option<Entry> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Side {
    Remote,
    Local,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Merged {
    pub result: Vec<String>,
    pub remote: Vec<Edit>,
    pub local: Vec<Edit>,
    /// which side's order the result follows when both moved songs.
    pub order_from: Side,
}

fn entries(keys: &[String]) -> Vec<Entry> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    keys.iter()
        .map(|k| {
            let n = seen.entry(k).or_default();
            *n += 1;
            Entry { key: k.clone(), copy: *n - 1 }
        })
        .collect()
}

fn counts(keys: &[String]) -> HashMap<&str, i64> {
    let mut c = HashMap::new();
    for k in keys {
        *c.entry(k.as_str()).or_default() += 1;
    }
    c
}

/// whether `side` keeps the base's order for the keys both still hold.
fn same_order(base: &[Entry], side: &[Entry]) -> bool {
    let in_base: HashSet<&Entry> = base.iter().collect();
    let in_side: HashSet<&Entry> = side.iter().collect();
    base.iter().filter(|e| in_side.contains(e)).eq(side.iter().filter(|e| in_base.contains(e)))
}

/// merges the remote and local lists against the base.
pub fn merge(base: &[String], remote: &[String], local: &[String]) -> Merged {
    merge_with(base, remote, local, |_| true)
}

/// like [`merge`], for a remote that can't hold every key (a song only in the library): such a
/// key counts as unchanged there, and the remote's edits leave it out.
pub fn merge_with(base: &[String], remote: &[String], local: &[String], remote_holds: impl Fn(&str) -> bool) -> Merged {
    let (b, mut r, l) = (counts(base), counts(remote), counts(local));
    for (k, n) in &b {
        if !remote_holds(k) {
            r.insert(k, *n);
        }
    }
    let keys: HashSet<&str> = b.keys().chain(r.keys()).chain(l.keys()).copied().collect();
    let want: HashMap<&str, usize> = keys
        .into_iter()
        .map(|k| {
            let at = |m: &HashMap<&str, i64>| m.get(k).copied().unwrap_or(0);
            let (b, dr, dl) = (at(&b), at(&r) - at(&b), at(&l) - at(&b));
            let n = if dr == 0 {
                b + dl
            } else if dl == 0 || dr.signum() != dl.signum() {
                b + dr + dl
            } else {
                // both added (or both removed) the same song: once, not twice.
                b + if dr.abs() >= dl.abs() { dr } else { dl }
            };
            (k, n.max(0) as usize)
        })
        .collect();
    let (eb, er, el) = (entries(base), entries(remote), entries(local));
    let order_from = if same_order(&eb, &er) && !same_order(&eb, &el) { Side::Local } else { Side::Remote };
    let (lead, other) = if order_from == Side::Remote { (&er, &el) } else { (&el, &er) };
    let keep = |e: &Entry| e.copy < want.get(e.key.as_str()).copied().unwrap_or(0);
    let mut result: Vec<Entry> = lead.iter().filter(|e| keep(e)).cloned().collect();
    let mut placed: HashSet<Entry> = result.iter().cloned().collect();
    // the other side's entries the lead lacks go before the nearest placed entry that follows them
    // there, else last, so songs added at the end stay at the end.
    let mut next: Option<Entry> = None;
    for e in other.iter().rev() {
        if keep(e) && !placed.contains(e) {
            let at = next.as_ref().and_then(|n| result.iter().position(|x| x == n)).unwrap_or(result.len());
            result.insert(at, e.clone());
            placed.insert(e.clone());
        }
        if placed.contains(e) {
            next = Some(e.clone());
        }
    }
    let remote_target: Vec<Entry> = result.iter().filter(|e| remote_holds(&e.key)).cloned().collect();
    Merged { result: result.iter().map(|e| e.key.clone()).collect(), remote: edits(&er, &remote_target), local: edits(&el, &result), order_from }
}

/// positions in `items` of the longest run that's increasing, as a set of indexes.
fn longest_rising(items: &[usize]) -> HashSet<usize> {
    let mut tails: Vec<usize> = Vec::new();
    let mut prev: Vec<Option<usize>> = vec![None; items.len()];
    for i in 0..items.len() {
        let at = tails.partition_point(|&t| items[t] < items[i]);
        prev[i] = at.checked_sub(1).map(|p| tails[p]);
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut out = HashSet::new();
    let mut at = tails.last().copied();
    while let Some(i) = at {
        out.insert(i);
        at = prev[i];
    }
    out
}

/// the steps that turn one list of keys into another.
pub fn edits_between(from: &[String], to: &[String]) -> Vec<Edit> {
    edits(&entries(from), &entries(to))
}

/// the steps that turn `from` into `to`: removals from the bottom up, then each entry that isn't
/// in the longest run already in order is moved or inserted right after its new neighbor.
fn edits(from: &[Entry], to: &[Entry]) -> Vec<Edit> {
    let target: HashMap<&Entry, usize> = to.iter().enumerate().map(|(i, e)| (e, i)).collect();
    let mut out = Vec::new();
    let mut list: Vec<Entry> = from.to_vec();
    for i in (0..list.len()).rev() {
        if !target.contains_key(&list[i]) {
            out.push(Edit::Remove { index: i, entry: list.remove(i) });
        }
    }
    let ranks: Vec<usize> = list.iter().map(|e| target[e]).collect();
    let stay: HashSet<Entry> = longest_rising(&ranks).into_iter().map(|i| list[i].clone()).collect();
    for (i, e) in to.iter().enumerate() {
        if stay.contains(e) {
            continue;
        }
        let after = i.checked_sub(1).map(|p| to[p].clone());
        let place = |list: &[Entry]| after.as_ref().map_or(0, |a| list.iter().position(|x| x == a).expect("placed before") + 1);
        match list.iter().position(|x| x == e) {
            Some(from) => {
                list.remove(from);
                let to = place(&list);
                list.insert(to, e.clone());
                if from != to {
                    out.push(Edit::Move { from, to, entry: e.clone(), after });
                }
            }
            None => {
                let index = place(&list);
                list.insert(index, e.clone());
                out.push(Edit::Insert { index, entry: e.clone(), after });
            }
        }
    }
    debug_assert_eq!(list, to);
    out
}

/// applies edits to a list of keys, as a service or the playlist would.
pub fn apply(list: &mut Vec<String>, edits: &[Edit]) {
    for e in edits {
        match e {
            Edit::Remove { index, .. } => {
                list.remove(*index);
            }
            Edit::Move { from, to, .. } => {
                let k = list.remove(*from);
                list.insert(*to, k);
            }
            Edit::Insert { index, entry, .. } => list.insert(*index, entry.key.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn check(base: &str, remote: &str, local: &str, want: &str) -> Merged {
        let m = merge(&v(base), &v(remote), &v(local));
        assert_eq!(m.result, v(want), "merged");
        for (side, edits) in [(remote, &m.remote), (local, &m.local)] {
            let mut list = v(side);
            apply(&mut list, edits);
            assert_eq!(list, v(want), "edits from {side:?}: {edits:?}");
        }
        m
    }

    #[test]
    fn nothing_changed_means_no_edits() {
        let m = check("a b c", "a b c", "a b c", "a b c");
        assert!(m.remote.is_empty() && m.local.is_empty());
    }

    #[test]
    fn each_sides_changes_reach_the_other() {
        // added remotely after b, removed locally, added locally at the top.
        check("a b c d", "a b x c d", "z a b d", "z a b x d");
    }

    #[test]
    fn a_song_added_on_both_sides_is_kept_once() {
        let m = check("a b", "a b x", "a x b", "a b x");
        assert_eq!(m.local, vec![Edit::Move { from: 1, to: 2, entry: Entry { key: "x".into(), copy: 0 }, after: Some(Entry { key: "b".into(), copy: 0 }) }]);
        assert!(m.remote.is_empty());
    }

    #[test]
    fn a_song_removed_on_one_side_and_moved_on_the_other_is_removed() {
        check("a b c", "c a b", "a c", "c a");
    }

    #[test]
    fn a_reorder_follows_the_side_that_reordered() {
        let m = check("a b c d", "a b c d e", "d c b a", "d c b a e");
        assert_eq!(m.order_from, Side::Local);
        assert_eq!(m.remote.len(), 3, "only the moved songs move: {:?}", m.remote);
        let m = check("a b c d", "b a c d", "a b c d x", "b a c d x");
        assert_eq!(m.order_from, Side::Remote);
    }

    #[test]
    fn duplicates_are_counted_not_merged_away() {
        check("a b a", "a b a", "a b", "a b");
        check("a b", "a b a", "a b", "a b a");
        check("a", "a a", "a a", "a a");
    }

    #[test]
    fn songs_the_remote_cant_hold_stay_local() {
        let holds = |k: &str| !k.starts_with("song:");
        let m = merge_with(&v("a song:x b"), &v("a b c"), &v("a song:x b song:y"), holds);
        assert_eq!(m.result, v("a song:x b c song:y"));
        let mut remote = v("a b c");
        apply(&mut remote, &m.remote);
        assert_eq!(remote, v("a b c"), "nothing to send: {:?}", m.remote);
        let mut local = v("a song:x b song:y");
        apply(&mut local, &m.local);
        assert_eq!(local, m.result);
    }

    #[test]
    fn edits_always_reach_the_merge() {
        // a small generator, so the test needs no extra crate.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n) as usize
        };
        let keys = ["a", "b", "c", "d", "e", "f", "g", "h"];
        for _ in 0..3000 {
            let base: Vec<String> = (0..next(8)).map(|_| keys[next(8)].to_string()).collect();
            let mut change = |list: &Vec<String>| {
                let mut out = list.clone();
                for _ in 0..next(4) {
                    match next(3) {
                        0 if !out.is_empty() => {
                            let i = next(out.len() as u64);
                            out.remove(i);
                        }
                        1 => {
                            let i = next(out.len() as u64 + 1);
                            out.insert(i, keys[next(8)].to_string());
                        }
                        _ if out.len() > 1 => {
                            let i = next(out.len() as u64);
                            let k = out.remove(i);
                            let j = next(out.len() as u64 + 1);
                            out.insert(j, k);
                        }
                        _ => {}
                    }
                }
                out
            };
            let (remote, local) = (change(&base), change(&base));
            let m = merge(&base, &remote, &local);
            for (side, edits) in [(&remote, &m.remote), (&local, &m.local)] {
                let mut list = side.clone();
                apply(&mut list, edits);
                assert_eq!(list, m.result, "base {base:?} remote {remote:?} local {local:?}");
            }
            let again = merge(&m.result, &m.result, &m.result);
            assert!(again.remote.is_empty() && again.local.is_empty());
        }
    }
}
