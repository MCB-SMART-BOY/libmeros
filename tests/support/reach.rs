//! Positive-length reachability from independently supplied edges, for tests only.
extern crate alloc;
use alloc::{
    collections::{BTreeMap, BTreeSet},
    vec,
    vec::Vec,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Issue<T> {
    Missing { path: Vec<T> },
    Extra { object: T, closed: Vec<T> },
    Incomplete,
}

/// Compare sets. Charge each reported item and each full pass before reading it.
pub fn check<T: Copy + Ord>(
    edges: &[(T, T)],
    start: T,
    reported: &[T],
    budget: usize,
) -> Result<(), Issue<T>> {
    let mut left = budget
        .checked_sub(reported.len())
        .ok_or(Issue::Incomplete)?;
    let mut parent = BTreeMap::new();
    loop {
        left = left.checked_sub(edges.len()).ok_or(Issue::Incomplete)?;
        let before = parent.len();
        for &(x, y) in edges {
            if x == start || parent.contains_key(&x) {
                parent.entry(y).or_insert(x);
            }
        }
        if parent.len() == before {
            break;
        }
    }
    let answer: BTreeSet<_> = reported.iter().copied().collect();
    if let Some(&end) = parent.keys().find(|v| !answer.contains(*v)) {
        let mut path = vec![end];
        let mut x = end;
        loop {
            x = parent[&x];
            path.push(x);
            if x == start {
                path.reverse();
                return Err(Issue::Missing { path });
            }
        }
    }
    if let Some(object) = answer.into_iter().find(|v| !parent.contains_key(v)) {
        return Err(Issue::Extra {
            object,
            closed: parent.into_keys().collect(),
        });
    }
    Ok(())
}
