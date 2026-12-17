//! Reciprocal Rank Fusion (Cormack, Clarke & Büttcher, SIGIR 2009): merges ranked lists
//! without comparing their scores, which live on different scales (BM25 vs cosine distance).

use std::{collections::HashMap, hash::Hash};

/// The usual RRF constant: damps how much the very top ranks dominate.
pub(crate) const RRF_K: f64 = 60.0;

/// Every item of `lists` (each ranked best first) with its fused score, best first. An item's
/// score is the sum, over the lists it is in, of `1 / (RRF_K + rank)` with ranks from 1; an
/// item repeated within one list counts at its first rank only. Ties keep the order in which
/// items were first met, list by list.
pub(crate) fn rrf<T: Clone + Eq + Hash>(lists: &[Vec<T>]) -> Vec<(T, f64)> {
    let mut scores: HashMap<T, (f64, usize)> = HashMap::new();
    let mut met = 0;
    for list in lists {
        let mut seen = std::collections::HashSet::new();
        let mut rank = 0;
        for item in list {
            if !seen.insert(item) {
                continue;
            }
            rank += 1;
            let entry = scores.entry(item.clone()).or_insert_with(|| {
                met += 1;
                (0.0, met)
            });
            entry.0 += 1.0 / (RRF_K + rank as f64);
        }
    }
    let mut fused: Vec<(T, f64, usize)> = scores
        .into_iter()
        .map(|(item, (score, first))| (item, score, first))
        .collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.2.cmp(&b.2)));
    fused.into_iter().map(|(item, score, _)| (item, score)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_ranked_well_in_both_lists_beats_one_at_the_top_of_one_list() {
        let keyword = vec!["a", "b", "c"];
        let dense = vec!["d", "b", "e"];
        let fused: Vec<&str> = rrf(&[keyword, dense]).into_iter().map(|(i, _)| i).collect();
        // b: 1/62 + 1/62; a and d: 1/61 (a met first); c and e: 1/63 (c met first).
        assert_eq!(fused, ["b", "a", "d", "c", "e"]);
    }

    #[test]
    fn scores_are_the_sum_of_reciprocal_ranks() {
        let fused = rrf(&[vec!["x"], vec!["y", "x"]]);
        let x = fused.iter().find(|(i, _)| *i == "x").unwrap().1;
        assert!((x - (1.0 / 61.0 + 1.0 / 62.0)).abs() < 1e-12);
    }

    #[test]
    fn repeats_within_a_list_count_once_and_ties_keep_first_met_order() {
        let fused: Vec<&str> = rrf(&[vec!["p", "p", "q"], vec!["r"]])
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        // p: rank 1 → 1/61, q: rank 2 → 1/62, r: rank 1 → 1/61 (tied with p, met after it).
        assert_eq!(fused, ["p", "r", "q"]);
    }

    #[test]
    fn no_lists_fuse_to_nothing() {
        assert!(rrf::<u32>(&[]).is_empty());
        assert!(rrf::<u32>(&[vec![], vec![]]).is_empty());
    }
}
