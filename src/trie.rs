//! A radix trie of scored texts. Every node knows the best score below it, so that the best
//! texts with a given beginning are found without looking at the others.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

const ROOT: usize = 0;

#[derive(Debug, Clone)]
struct Node {
    /// What is added to the text of the node above. Texts are split between bytes.
    label: Vec<u8>,
    /// Sorted by the first byte of their labels, which all differ.
    children: Vec<usize>,
    /// What ends here, with its score.
    ends: Vec<(u32, f64)>,
    /// The best score here and below.
    best: f64,
    /// How many ends there are here and below.
    count: usize,
}

impl Node {
    fn new(label: &[u8]) -> Self {
        Self {
            label: label.to_vec(),
            children: Vec::new(),
            ends: Vec::new(),
            best: f64::NEG_INFINITY,
            count: 0,
        }
    }
}

/// Texts, each with numbers and their scores.
#[derive(Debug, Clone)]
pub struct Trie {
    nodes: Vec<Node>,
    /// Nodes that are no longer part of it.
    free: Vec<usize>,
}

impl Default for Trie {
    fn default() -> Self {
        Self {
            nodes: vec![Node::new(&[])],
            free: Vec::new(),
        }
    }
}

/// A number that was found, with the text it is under.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// The number.
    pub id: u32,
    /// Its score.
    pub score: f64,
    /// The whole text.
    pub key: String,
}

/// All texts that go on in the same way, up to the next slash.
#[derive(Debug, Clone, PartialEq)]
pub struct Branch {
    /// What they begin with, which ends in the slash.
    pub key: String,
    /// How many numbers are under them.
    pub count: usize,
    /// The best score among them.
    pub best: f64,
}

fn common(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Trie {
    fn add_node(&mut self, node: Node) -> usize {
        match self.free.pop() {
            Some(at) => {
                self.nodes[at] = node;
                at
            }
            None => {
                self.nodes.push(node);
                self.nodes.len() - 1
            }
        }
    }

    /// Where the child whose label starts with a byte is among the children, or would be.
    fn slot(&self, node: usize, byte: u8) -> std::result::Result<usize, usize> {
        let first = |&child: &usize| self.nodes[child].label.first().copied();
        self.nodes[node]
            .children
            .binary_search_by_key(&Some(byte), first)
    }

    /// Brings what nodes know of those below them up to date, from the last to the first.
    fn settle(&mut self, path: &[usize]) {
        for &at in path.iter().rev() {
            let node = &self.nodes[at];
            let own = node.ends.iter().map(|end| end.1);
            let below = node.children.iter().map(|&child| self.nodes[child].best);
            let best = own.chain(below).fold(f64::NEG_INFINITY, f64::max);
            let below = node.children.iter().map(|&child| self.nodes[child].count);
            let count = node.ends.len() + below.sum::<usize>();
            let node = &mut self.nodes[at];
            (node.best, node.count) = (best, count);
        }
    }

    /// Gives a number under a text a score.
    pub fn set(&mut self, key: &str, id: u32, score: f64) {
        let mut path = vec![ROOT];
        let mut at = ROOT;
        let mut rest = key.as_bytes();
        while let Some(&byte) = rest.first() {
            match self.slot(at, byte) {
                Err(slot) => {
                    let child = self.add_node(Node::new(rest));
                    self.nodes[at].children.insert(slot, child);
                    at = child;
                    rest = &[];
                }
                Ok(slot) => {
                    let child = self.nodes[at].children[slot];
                    let shared = common(&self.nodes[child].label, rest);
                    if shared < self.nodes[child].label.len() {
                        let below = self.nodes[child].label.split_off(shared);
                        let above = std::mem::replace(&mut self.nodes[child].label, below);
                        let mut middle = Node::new(&above);
                        middle.children.push(child);
                        let middle = self.add_node(middle);
                        self.nodes[at].children[slot] = middle;
                        at = middle;
                    } else {
                        at = child;
                    }
                    rest = &rest[shared..];
                }
            }
            path.push(at);
        }
        let ends = &mut self.nodes[at].ends;
        match ends.iter_mut().find(|end| end.0 == id) {
            Some(end) => end.1 = score,
            None => ends.push((id, score)),
        }
        self.settle(&path);
    }

    /// Takes a number from under a text.
    pub fn remove(&mut self, key: &str, id: u32) {
        let mut path = vec![ROOT];
        let mut at = ROOT;
        let mut rest = key.as_bytes();
        while let Some(&byte) = rest.first() {
            let Ok(slot) = self.slot(at, byte) else {
                return;
            };
            at = self.nodes[at].children[slot];
            match rest.strip_prefix(&self.nodes[at].label[..]) {
                Some(after) => rest = after,
                None => return,
            }
            path.push(at);
        }
        self.nodes[at].ends.retain(|end| end.0 != id);
        // Nodes that neither end anything nor branch are not needed.
        while at != ROOT && self.nodes[at].ends.is_empty() && self.nodes[at].children.is_empty() {
            path.pop();
            let above = path.last().copied().unwrap_or(ROOT);
            self.nodes[above].children.retain(|&child| child != at);
            self.free.push(at);
            at = above;
        }
        if at != ROOT
            && self.nodes[at].ends.is_empty()
            && let [only] = self.nodes[at].children[..]
        {
            let below = self.nodes[only].clone();
            let node = &mut self.nodes[at];
            node.label.extend_from_slice(&below.label);
            node.children = below.children;
            node.ends = below.ends;
            self.free.push(only);
        }
        self.settle(&path);
    }

    /// The first node whose text begins with `prefix`, and that text.
    fn locate(&self, prefix: &str) -> Option<(usize, Vec<u8>)> {
        let mut at = ROOT;
        let mut key = Vec::new();
        let mut rest = prefix.as_bytes();
        while let Some(&byte) = rest.first() {
            let slot = self.slot(at, byte).ok()?;
            at = self.nodes[at].children[slot];
            let label = &self.nodes[at].label;
            let shared = common(label, rest);
            if shared < label.len() && shared < rest.len() {
                return None;
            }
            key.extend_from_slice(label);
            rest = &rest[shared..];
        }
        Some((at, key))
    }

    /// The numbers under exactly this text.
    pub fn exact(&self, key: &str) -> &[(u32, f64)] {
        match self.locate(key) {
            Some((at, whole)) if whole == key.as_bytes() => &self.nodes[at].ends,
            _ => &[],
        }
    }

    /// The numbers under texts that begin with `prefix`, best first.
    pub fn top(&self, prefix: &str) -> Top<'_> {
        self.top_of(self.locate(prefix).into_iter().collect())
    }

    /// The numbers under texts that begin with nearly `prefix`, best first: with at most one
    /// letter too many, missing, different, or swapped with the next one. The first is right.
    pub fn near(&self, prefix: &str) -> Top<'_> {
        let wanted = prefix.as_bytes();
        let mut starts = Vec::new();
        let first: Vec<usize> = (0..=wanted.len()).collect();
        if let Some(Ok(slot)) = wanted.first().map(|&byte| self.slot(ROOT, byte)) {
            let child = self.nodes[ROOT].children[slot];
            self.near_below(child, &[], wanted, &[first], &mut starts);
        }
        self.top_of(starts)
    }

    /// `rows` are those of the table of distances between what was typed and the text so far.
    fn near_below(
        &self,
        node: usize,
        above: &[u8],
        wanted: &[u8],
        rows: &[Vec<usize>],
        starts: &mut Vec<(usize, Vec<u8>)>,
    ) {
        const MOST: usize = 1;
        let label = &self.nodes[node].label;
        let mut rows = rows.to_vec();
        let mut key = above.to_vec();
        for &byte in label {
            key.push(byte);
            let length = key.len();
            let last = &rows[length - 1];
            let mut row = vec![length];
            for (index, &want) in wanted.iter().enumerate() {
                let at = index + 1;
                let mut cost = (last[index] + usize::from(want != byte))
                    .min(last[at] + 1)
                    .min(row[index] + 1);
                let swapped =
                    length > 1 && index > 0 && want == key[length - 2] && wanted[index - 1] == byte;
                if swapped {
                    cost = cost.min(rows[length - 2][index - 1] + 1);
                }
                row.push(cost);
            }
            let reached = row.last().is_some_and(|&cost| cost <= MOST);
            let hopeless = row.iter().min().is_none_or(|&cost| cost > MOST);
            // A swap can still make good what the last row has wrong.
            let swappable = last.iter().min().is_some_and(|&cost| cost < MOST);
            rows.push(row);
            if reached {
                let whole = [above, label].concat();
                starts.push((node, whole));
                return;
            }
            if hopeless && !swappable {
                return;
            }
        }
        for &child in &self.nodes[node].children {
            self.near_below(child, &key, wanted, &rows, starts);
        }
    }

    fn top_of(&self, starts: Vec<(usize, Vec<u8>)>) -> Top<'_> {
        let waiting = starts
            .into_iter()
            .map(|(node, key)| Waiting {
                score: self.nodes[node].best,
                key,
                what: What::Node(node),
            })
            .collect();
        Top {
            trie: self,
            waiting,
        }
    }

    /// How the texts that begin with `prefix` go on, up to the next slash, best first.
    pub fn branches(&self, prefix: &str) -> Vec<Branch> {
        let mut found = Vec::new();
        let mut waiting = Vec::new();
        if let Some((node, key)) = self.locate(prefix) {
            waiting.push((node, key, prefix.len()));
        }
        while let Some((at, key, seen)) = waiting.pop() {
            let node = &self.nodes[at];
            match key[seen..].iter().position(|&byte| byte == b'/') {
                Some(slash) => found.push(Branch {
                    key: text(&key[..=seen + slash]),
                    count: node.count,
                    best: node.best,
                }),
                None => waiting.extend(node.children.iter().map(|&child| {
                    let whole = [&key[..], &self.nodes[child].label].concat();
                    (child, whole, key.len())
                })),
            }
        }
        found.sort_by(|a, b| b.best.total_cmp(&a.best).then_with(|| a.key.cmp(&b.key)));
        found
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Node(usize),
    End(u32),
}

/// Something to look at, or a number to give out.
#[derive(Debug, Clone)]
struct Waiting {
    score: f64,
    key: Vec<u8>,
    what: What,
}

impl Ord for Waiting {
    fn cmp(&self, other: &Self) -> Ordering {
        // Of equal ones, the shorter text goes first.
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.key.len().cmp(&self.key.len()))
            .then_with(|| other.key.cmp(&self.key))
    }
}

impl PartialOrd for Waiting {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Waiting {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Waiting {}

/// Numbers in the order of their scores.
pub struct Top<'a> {
    trie: &'a Trie,
    waiting: BinaryHeap<Waiting>,
}

impl Iterator for Top<'_> {
    type Item = Found;

    fn next(&mut self) -> Option<Found> {
        loop {
            let Waiting { score, key, what } = self.waiting.pop()?;
            let at = match what {
                What::Node(at) => at,
                What::End(id) => {
                    return Some(Found {
                        id,
                        score,
                        key: text(&key),
                    });
                }
            };
            let node = &self.trie.nodes[at];
            for &(id, score) in &node.ends {
                self.waiting.push(Waiting {
                    score,
                    key: key.clone(),
                    what: What::End(id),
                });
            }
            for &child in &node.children {
                let below = &self.trie.nodes[child];
                self.waiting.push(Waiting {
                    score: below.best,
                    key: [&key[..], &below.label].concat(),
                    what: What::Node(child),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trie(keys: &[(&str, f64)]) -> Trie {
        let mut trie = Trie::default();
        for (id, (key, score)) in keys.iter().enumerate() {
            trie.set(key, id as u32, *score);
        }
        trie
    }

    fn ids(top: Top<'_>) -> Vec<u32> {
        top.map(|found| found.id).collect()
    }

    #[test]
    fn the_best_texts_with_a_beginning_come_first() {
        let keys = [
            ("news.example/", 3.0),
            ("news.example/item", 9.0),
            ("next.example/", 5.0),
            ("other.example/", 99.0),
            ("ne", 1.0),
        ];
        let trie = trie(&keys);
        assert_eq!(ids(trie.top("ne")), [1, 2, 0, 4]);
        assert_eq!(ids(trie.top("news.example/i")), [1]);
        assert_eq!(ids(trie.top("")), [3, 1, 2, 0, 4]);
        assert!(ids(trie.top("nex!")).is_empty() && ids(trie.top("zzz")).is_empty());
        let first = trie.top("new").next();
        assert_eq!(first.map(|found| found.key), Some(keys[1].0.to_owned()));
        assert_eq!(trie.exact("ne"), [(4, 1.0)]);
        assert!(trie.exact("n").is_empty() && trie.exact("news").is_empty());
    }

    /// A small generator of numbers that are always the same.
    fn numbers(mut state: u64) -> impl FnMut(u64) -> u64 {
        move |below| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        }
    }

    #[test]
    fn it_agrees_with_a_plain_list() {
        let mut number = numbers(0x9E37_79B9_7F4A_7C15);
        let mut trie = Trie::default();
        let mut list: Vec<(String, u32, f64)> = Vec::new();
        for _ in 0..4000 {
            let length = number(7);
            let key: String = (0..length)
                .map(|_| ['a', 'b', '/', 'é'][number(4) as usize])
                .collect();
            let (id, score) = (number(3) as u32, number(1000) as f64);
            let same = |entry: &(String, u32, f64)| entry.0 == key && entry.1 == id;
            if number(3) == 0 {
                trie.remove(&key, id);
                list.retain(|entry| !same(entry));
            } else {
                trie.set(&key, id, score);
                list.retain(|entry| !same(entry));
                list.push((key.clone(), id, score));
            }
            let start: String = key.chars().take(2).collect();
            let mut expected: Vec<f64> = list
                .iter()
                .filter(|entry| entry.0.starts_with(&start))
                .map(|entry| entry.2)
                .collect();
            expected.sort_by(|a, b| b.total_cmp(a));
            let found: Vec<f64> = trie.top(&start).map(|found| found.score).collect();
            assert_eq!(found, expected, "under {start:?}");
            let held: usize = trie.branches(&start).iter().map(|b| b.count).sum();
            let deeper = list.iter().filter(|entry| {
                let rest = entry.0.strip_prefix(&start);
                rest.is_some_and(|rest| rest.contains('/'))
            });
            assert_eq!(held, deeper.count(), "branches of {start:?}");
        }
        for (key, id, _) in list {
            trie.remove(&key, id);
        }
        // Nothing is left over.
        assert!(trie.nodes[ROOT].children.is_empty());
        assert_eq!(trie.nodes.len(), trie.free.len() + 1);
    }

    #[test]
    fn one_slip_of_the_fingers_is_forgiven() {
        let trie = trie(&[
            ("github.com", 2.0),
            ("gitlab.com", 1.0),
            ("mithub.com", 9.0),
        ]);
        for typed in ["gihtub", "githb", "gitthub", "gixhub", "githug", "github"] {
            assert_eq!(ids(trie.near(typed)).first(), Some(&0), "{typed}");
        }
        assert_eq!(ids(trie.near("gitlba")), [1]);
        assert!(ids(trie.near("ghitbu")).is_empty());
        assert!(ids(trie.near("xithub")).is_empty() && ids(trie.near("")).is_empty());
    }

    #[test]
    fn it_tells_how_texts_go_on() {
        let trie = trie(&[
            ("a.com/", 1.0),
            ("a.com/rust/x", 2.0),
            ("a.com/rust/y/z", 7.0),
            ("a.com/ruby/x", 3.0),
            ("a.com/r", 9.0),
        ]);
        let of = |prefix: &str| -> Vec<(String, usize)> {
            let branches = trie.branches(prefix).into_iter();
            branches.map(|branch| (branch.key, branch.count)).collect()
        };
        assert_eq!(
            of("a.com/"),
            [("a.com/rust/".to_owned(), 2), ("a.com/ruby/".to_owned(), 1)]
        );
        assert_eq!(of("a.com/rust/"), [("a.com/rust/y/".to_owned(), 1)]);
        assert_eq!(of("a."), [("a.com/".to_owned(), 5)]);
        assert!(of("b").is_empty());
    }
}
