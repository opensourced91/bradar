use super::UnionFind;

#[test]
fn union_find_merges_sets_and_compresses_paths() {
    let mut uf = UnionFind::default();
    let [a, b, c, d, e] = [(); 5].map(|_| uf.add());
    assert_eq!([a, b, c, d, e], [0, 1, 2, 3, 4]);
    assert!(uf.union(a, b));
    assert!(!uf.union(b, a), "already one set");
    assert!(uf.union(c, d));
    assert_ne!(uf.find(a), uf.find(c));
    assert!(uf.union(d, e));
    // Union by size: {a, b} hangs under the bigger {c, d, e}.
    assert!(uf.union(a, e));
    let root = uf.find(c);
    assert!([a, b, c, d, e].iter().all(|&x| uf.find(x) == root));
    assert_eq!(uf.size[root], 5);
    // Path compression: after a find, every element points straight at the root.
    assert!(uf.parent.iter().all(|&p| p == root));
}

#[test]
fn a_long_chain_flattens_after_one_find() {
    // Build a deep chain by hand (unions by size never make one) and find its tail.
    let mut uf = UnionFind::default();
    let n = 10_000;
    for _ in 0..n {
        uf.add();
    }
    for (x, parent) in uf.parent.iter_mut().enumerate().skip(1) {
        *parent = x - 1;
    }
    assert_eq!(uf.find(n - 1), 0);
    assert!(
        uf.parent.iter().all(|&p| p == 0),
        "one find flattened it all"
    );
}

// D59: the path is the unique route in a tree, so rooting the forest once and
// lifting through the deepest common ancestor must give exactly the old bread-first search's
// links, in the same order, on chain, star and balanced groups.
#[test]
fn a_rooted_forest_gives_every_pair_the_same_path_as_a_search() {
    use super::*;
    use std::collections::HashMap;

    fn forest(n: usize, edges: &[(usize, usize)]) -> Graph<'static> {
        let mut links = Vec::new();
        let mut adjacent: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for (at, &(a, b)) in edges.iter().enumerate() {
            let txid: &'static str = Box::leak(format!("tx{at}").into_boxed_str());
            let link = Link {
                kind: LinkKind::SpentTogether,
                txid,
            };
            links.push((a, b, link));
            adjacent[a].push((b, at));
            adjacent[b].push((a, at));
        }
        let mut graph = Graph {
            nodes: HashMap::new(),
            group: vec![0; n],
            change: HashMap::new(),
            peel: HashMap::new(),
            links,
            adjacent,
            parent: Vec::new(),
            depth: Vec::new(),
            incoming: Vec::new(),
        };
        graph.root_forest();
        graph
    }

    // The retired implementation, verbatim in shape: a breadth-first search per pair.
    fn search<'a>(graph: &Graph<'a>, from: usize, to: usize) -> Option<Vec<Link<'a>>> {
        let mut came: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut queue = std::collections::VecDeque::from([from]);
        while let Some(at) = queue.pop_front() {
            if at == to {
                break;
            }
            for &(next, link) in &graph.adjacent[at] {
                if next != from && !came.contains_key(&next) {
                    came.insert(next, (at, link));
                    queue.push_back(next);
                }
            }
        }
        if from != to && !came.contains_key(&to) {
            return None;
        }
        let mut path = Vec::new();
        let mut at = to;
        while let Some(&(prev, link)) = came.get(&at) {
            path.push(graph.links[link].2);
            at = prev;
        }
        path.reverse();
        Some(path)
    }

    let chain: Vec<(usize, usize)> = (0..199).map(|i| (i, i + 1)).collect();
    let star: Vec<(usize, usize)> = (1..201).map(|i| (0, i)).collect();
    let balanced: Vec<(usize, usize)> = (1..511).map(|i| ((i - 1) / 2, i)).collect();
    for (name, n, edges) in [
        ("chain", 200, chain),
        ("star", 201, star),
        ("balanced", 511, balanced),
    ] {
        let graph = forest(n, &edges);
        // A stride over the targets keeps the old search affordable in a debug test; every
        // start is covered, and the last node is always one of the targets.
        let targets: Vec<usize> = (0..n).step_by(13).chain([n - 1]).collect();
        for from in 0..n {
            for &to in &targets {
                assert_eq!(
                    graph.path(from, to),
                    search(&graph, from, to),
                    "{name}: {from} -> {to}"
                );
            }
        }
    }
    // Nodes in different trees have no path.
    let mut two = forest(4, &[(0, 1), (2, 3)]);
    two.group = vec![0, 0, 2, 2];
    two.parent = vec![0, 0, 2, 2];
    assert!(two.path(0, 1).is_some());
    assert!(two.path(0, 3).is_none());
}
