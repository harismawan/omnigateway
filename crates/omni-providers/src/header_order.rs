//! The header-table merge and ordering the client fingerprints share.
//!
//! Names compare ignoring ASCII case everywhere; the casing written is always
//! the entry's own. Each profile composes these in its own sequence (one
//! order, an override instead of the default, or the default then the
//! override), which stays visible at the call site.

/// One header as written: name casing and value exactly as sent.
pub(crate) type Header = (String, String);

/// Folds `extra` into `base`: each pair replaces the first entry whose name
/// matches it, at that entry's position and with the pair's own casing and
/// value; a pair matching nothing appends.
pub(crate) fn merge(base: &mut Vec<Header>, extra: Vec<Header>) {
    for pair in extra {
        match base
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&pair.0))
        {
            Some(slot) => *slot = pair,
            None => base.push(pair),
        }
    }
}

/// `headers` reordered by `order`: each listed name takes the first entry not
/// yet placed whose name matches it (a name matching none places nothing; a
/// repeated name takes the next match), then every unplaced entry follows in
/// its existing order.
pub(crate) fn by<S: AsRef<str>>(headers: Vec<Header>, order: &[S]) -> Vec<Header> {
    let mut slots: Vec<Option<Header>> = headers.into_iter().map(Some).collect();
    let mut out = Vec::with_capacity(slots.len());
    for name in order {
        let name = name.as_ref();
        let slot = slots.iter_mut().find(|s| {
            s.as_ref()
                .is_some_and(|(k, _)| k.eq_ignore_ascii_case(name))
        });
        if let Some(slot) = slot {
            out.extend(slot.take());
        }
    }
    out.extend(slots.into_iter().flatten());
    out
}

/// An `OMNI_ORDER_*` value as an order: comma-separated names, each trimmed
/// as JS trims, kept only when `keep` admits it. Empty means the caller's
/// default applies.
pub(crate) fn names(raw: Option<&str>, keep: fn(&str) -> bool) -> Vec<String> {
    raw.unwrap_or("")
        .split(',')
        .map(omni_ir::js::trim)
        .filter(|s| keep(s))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Header, by, merge, names};

    fn table(pairs: &[(&str, &str)]) -> Vec<Header> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn an_order_name_matches_ignoring_ascii_case_and_keeps_the_entry_casing() {
        let out = by(table(&[("a", "1"), ("X-Thing", "2")]), &["x-THING", "A"]);
        assert_eq!(out, table(&[("X-Thing", "2"), ("a", "1")]));
    }

    #[test]
    fn an_order_name_matching_nothing_places_nothing() {
        let out = by(table(&[("a", "1"), ("b", "2")]), &["missing", "b"]);
        assert_eq!(out, table(&[("b", "2"), ("a", "1")]));
    }

    #[test]
    fn a_repeated_order_name_takes_the_next_unplaced_match() {
        let headers = table(&[("k", "1"), ("a", "2"), ("K", "3"), ("b", "4")]);
        // Named once: the first `k` moves, the second keeps its place among
        // the rest.
        assert_eq!(
            by(headers.clone(), &["b", "k"]),
            table(&[("b", "4"), ("k", "1"), ("a", "2"), ("K", "3")])
        );
        // Named twice: both move, in their existing order.
        assert_eq!(
            by(headers.clone(), &["k", "b", "k"]),
            table(&[("k", "1"), ("b", "4"), ("K", "3"), ("a", "2")])
        );
        // Named more often than present: the extra mention places nothing.
        assert_eq!(
            by(headers, &["k", "k", "k", "a"]),
            table(&[("k", "1"), ("K", "3"), ("a", "2"), ("b", "4")])
        );
    }

    #[test]
    fn unlisted_entries_follow_in_their_existing_order() {
        let headers = table(&[("d", "1"), ("c", "2"), ("b", "3"), ("a", "4")]);
        assert_eq!(
            by(headers.clone(), &["b"]),
            table(&[("b", "3"), ("d", "1"), ("c", "2"), ("a", "4")])
        );
        assert_eq!(by(headers.clone(), &[] as &[&str]), headers);
    }

    #[test]
    fn an_extra_replaces_the_first_match_in_place_or_appends() {
        let mut base = table(&[("Accept", "x"), ("b", "1"), ("accept", "y")]);
        merge(
            &mut base,
            table(&[("ACCEPT", "json"), ("new", "n"), ("B", "2"), ("NEW", "m")]),
        );
        // `ACCEPT` takes the first `accept`'s slot with its own casing; the
        // second base `accept` is untouched. `new` appends, and the later
        // `NEW` replaces that appended entry rather than appending again.
        assert_eq!(
            base,
            table(&[
                ("ACCEPT", "json"),
                ("B", "2"),
                ("accept", "y"),
                ("NEW", "m")
            ])
        );
    }

    #[test]
    fn an_override_keeps_only_admitted_trimmed_names() {
        let keep = |s: &str| !s.is_empty() && !s.contains('!');
        assert_eq!(names(Some(" a ,, b!,\u{a0}c\t"), keep), ["a", "c"]);
        assert!(names(Some(" , "), keep).is_empty());
        assert!(names(None, keep).is_empty());
    }
}
