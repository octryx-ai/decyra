//! What needs what: lanes, the order between resources, the critical path.

use std::collections::BTreeSet;

use super::Graph;

impl Graph {
    /// Reader → writers, edges and conflicts (the earlier writer first) together.
    fn needs(&self) -> Vec<BTreeSet<usize>> {
        let mut needs = vec![BTreeSet::new(); self.resources.len()];
        for &(from, to) in self.edges.keys() {
            if from < to {
                needs[to].insert(from);
            }
        }
        for by in self.conflicts.values() {
            for pair in by.windows(2) {
                needs[pair[0].max(pair[1])].insert(pair[0].min(pair[1]));
            }
        }
        needs
    }

    /// Lane of each resource: 0 for one that needs none, else one more than
    /// the deepest it needs.
    pub fn lanes(&self) -> Vec<usize> {
        let mut lane: Vec<usize> = Vec::with_capacity(self.resources.len());
        for needs in self.needs() {
            let deepest = needs.iter().map(|&n| lane[n] + 1).max().unwrap_or(0);
            lane.push(deepest);
        }
        lane
    }

    /// Per resource every resource it needs, directly or through others.
    pub fn ordered(&self) -> Vec<BTreeSet<usize>> {
        let mut before: Vec<BTreeSet<usize>> = Vec::with_capacity(self.resources.len());
        for needs in self.needs() {
            let mut all = BTreeSet::new();
            for n in needs {
                all.insert(n);
                all.extend(before[n].iter().copied());
            }
            before.push(all);
        }
        before
    }

    /// The longest chain of resources by weight (milliseconds, else steps);
    /// of equal ones the earlier.
    pub fn critical(&self, weight: &dyn Fn(usize) -> f64) -> (Vec<usize>, f64) {
        let mut best: Vec<(f64, Option<usize>)> = Vec::with_capacity(self.resources.len());
        for (i, needs) in self.needs().into_iter().enumerate() {
            let prev = (needs.iter().map(|&n| (best[n].0, n)))
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
            best.push((prev.map_or(0.0, |p| p.0) + weight(i), prev.map(|p| p.1)));
        }
        let Some(mut at) =
            (0..best.len()).max_by(|&a, &b| best[a].0.total_cmp(&best[b].0).then(b.cmp(&a)))
        else {
            return (Vec::new(), 0.0);
        };
        let total = best[at].0;
        let mut path = vec![at];
        while let Some(prev) = best[at].1 {
            path.push(prev);
            at = prev;
        }
        path.reverse();
        (path, total)
    }

    pub fn index(&self, resource: &str) -> Option<usize> {
        self.resources.iter().position(|r| r.name == resource)
    }
}
