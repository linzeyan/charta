//! Force-directed placement after d3-force's defaults: links pull toward a
//! rest length, every pair of nodes repels, weak x/y forces keep separate
//! components from drifting apart, and the system cools over 300 ticks.
//!
//! The many-body force is Barnes–Hut, as in d3: a far enough cell of a
//! quadtree pushes as one body at its centroid. Both ports build the tree
//! the same way (nodes inserted in index order, a fixed quadrant order,
//! cells summed children first) and walk it in the same order, so the
//! approximation, and every jiggle drawn on the way, comes out bit-identical.

use std::sync::{Arc, Mutex, PoisonError};

use super::hierarchy::Lcg;

const TICKS: usize = 300;
/// 1 − 0.001^(1/300), d3's default: alpha falls from 1 to 0.001 over the
/// ticks. A literal so neither port depends on its `pow`.
const ALPHA_DECAY: f64 = 0.022_762_779_044_189_33;
/// d3's velocity decay of 0.4: each tick keeps 60% of the velocity.
const VELOCITY_KEEP: f64 = 0.6;
const DISTANCE: f64 = 30.0;
const CHARGE: f64 = -30.0;
const GRAVITY: f64 = 0.05;
/// d3's Barnes–Hut θ of 0.9, squared: a cell narrower than θ times its
/// distance pushes as one body.
const THETA2: f64 = 0.81;
/// Cells stop splitting this deep; nodes closer than that share a leaf.
const MAX_DEPTH: u32 = 32;

/// No node, in a leaf's list.
const NONE: usize = usize::MAX;

/// A quadtree cell over the square at (`x`, `y`) of side `size`: how many
/// nodes it holds and their centroid, and either four children in a row, the
/// first at `kids`, or, as a leaf (`kids` 0: that is the root), the nodes
/// themselves, a list from `head` to `tail` through [`Quadtree::next`].
struct Cell {
    x: f64,
    y: f64,
    size: f64,
    depth: u32,
    count: usize,
    cx: f64,
    cy: f64,
    kids: usize,
    head: usize,
    tail: usize,
}

impl Cell {
    fn new(x: f64, y: f64, size: f64, depth: u32) -> Self {
        Cell {
            x,
            y,
            size,
            depth,
            count: 0,
            cx: 0.0,
            cy: 0.0,
            kids: 0,
            head: NONE,
            tail: NONE,
        }
    }

    /// Which child holds (`px`, `py`): right adds 1, lower adds 2.
    fn quadrant(&self, px: f64, py: f64) -> usize {
        let half = self.size / 2.0;
        usize::from(px >= self.x + half) + 2 * usize::from(py >= self.y + half)
    }
}

/// The quadtree over a set of points, root first; a child always comes after
/// its parent. It is built again on every tick, in the same memory.
#[derive(Default)]
struct Quadtree {
    cells: Vec<Cell>,
    next: Vec<usize>,
    stack: Vec<usize>,
}

impl Quadtree {
    fn build(&mut self, p: &[(f64, f64)]) {
        let Quadtree { cells, next, .. } = self;
        let (mut x0, mut y0, mut x1, mut y1) = (p[0].0, p[0].1, p[0].0, p[0].1);
        for &(x, y) in p {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let size = (x1 - x0).max(y1 - y0);
        cells.clear();
        cells.push(Cell::new(x0, y0, if size > 0.0 { size } else { 1.0 }, 0));
        next.clear();
        for (i, &(px, py)) in p.iter().enumerate() {
            next.push(NONE);
            let mut c = 0;
            loop {
                let first = cells.len();
                let cell = &mut cells[c];
                if cell.kids != 0 {
                    c = cell.kids + cell.quadrant(px, py);
                    continue;
                }
                if cell.head == NONE {
                    (cell.head, cell.tail) = (i, i);
                    break;
                }
                if p[cell.head] == (px, py) || cell.depth == MAX_DEPTH {
                    next[cell.tail] = i;
                    cell.tail = i;
                    break;
                }
                // Split: the nodes here (all at one spot) move down a level,
                // and the new one tries again.
                let (x, y, half, depth) = (cell.x, cell.y, cell.size / 2.0, cell.depth + 1);
                let (head, tail) = (cell.head, cell.tail);
                let to = first + cell.quadrant(p[head].0, p[head].1);
                cell.kids = first;
                for k in 0..4 {
                    let (dx, dy) = ((k % 2) as f64 * half, (k / 2) as f64 * half);
                    cells.push(Cell::new(x + dx, y + dy, half, depth));
                }
                (cells[to].head, cells[to].tail) = (head, tail);
            }
        }
        // Children come after parents, so backward is children first.
        for c in (0..cells.len()).rev() {
            let (mut count, mut sx, mut sy) = (0, 0.0, 0.0);
            let kids = cells[c].kids;
            if kids != 0 {
                for kid in &cells[kids..kids + 4] {
                    let w = kid.count as f64;
                    count += kid.count;
                    sx += w * kid.cx;
                    sy += w * kid.cy;
                }
            } else {
                let mut j = cells[c].head;
                while j != NONE {
                    count += 1;
                    sx += p[j].0;
                    sy += p[j].1;
                    j = next[j];
                }
            }
            let cell = &mut cells[c];
            cell.count = count;
            if count > 0 {
                cell.cx = sx / count as f64;
                cell.cy = sy / count as f64;
            }
        }
    }

    /// Adds every node's push from all the others to `v`, Barnes–Hut style.
    fn many_body(&mut self, p: &[(f64, f64)], v: &mut [(f64, f64)], alpha: f64, rng: &mut Lcg) {
        self.build(p);
        let Quadtree { cells, next, stack } = self;
        for i in 0..p.len() {
            stack.push(0);
            while let Some(c) = stack.pop() {
                let cell = &cells[c];
                if cell.count == 0 {
                    continue;
                }
                let mut x = cell.cx - p[i].0;
                let mut y = cell.cy - p[i].1;
                let mut l = x * x + y * y;
                let far = cell.size * cell.size / THETA2 < l;
                if !far {
                    if cell.kids != 0 {
                        // Pushed backward, so the children are visited in order.
                        stack.extend((cell.kids..cell.kids + 4).rev());
                        continue;
                    }
                    if cell.head == i && cell.tail == i {
                        continue;
                    }
                }
                if x == 0.0 {
                    x = jiggle(rng);
                    l += x * x;
                }
                if y == 0.0 {
                    y = jiggle(rng);
                    l += y * y;
                }
                // d3's minimum distance of 1 keeps near-coincident nodes from
                // flinging each other off to infinity.
                if l < 1.0 {
                    l = l.sqrt();
                }
                let others = if far {
                    cell.count
                } else {
                    let (mut n, mut j) = (0, cell.head);
                    while j != NONE {
                        n += usize::from(j != i);
                        j = next[j];
                    }
                    n
                };
                let w = CHARGE * others as f64 * alpha / l;
                v[i].0 += x * w;
                v[i].1 += y * w;
            }
        }
    }
}

fn jiggle(rng: &mut Lcg) -> f64 {
    (rng.next() - 0.5) * 1e-6
}

/// A graph and where its nodes ended up.
struct Laid {
    n: usize,
    edges: Vec<(usize, usize)>,
    p: Arc<Vec<(f64, f64)>>,
}

/// The last few layouts, newest first: egui, Gio and MyGo lay a chart out
/// again on every frame, and the simulation costs far more than the rest of
/// the chart.
static RECENT: Mutex<Vec<Laid>> = Mutex::new(Vec::new());
const MAX_RECENT: usize = 4;

/// Positions for `n` nodes joined by `edges`, in layout units centered on
/// the origin; the caller scales them to the plot.
pub(crate) fn force(n: usize, edges: &[(usize, usize)]) -> Arc<Vec<(f64, f64)>> {
    let recent = || RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(l) = recent().iter().find(|l| l.n == n && l.edges == edges) {
        return l.p.clone();
    }
    let p = Arc::new(simulate(n, edges));
    let mut recent = recent();
    recent.insert(
        0,
        Laid {
            n,
            edges: edges.to_vec(),
            p: p.clone(),
        },
    );
    recent.truncate(MAX_RECENT);
    p
}

fn simulate(n: usize, edges: &[(usize, usize)]) -> Vec<(f64, f64)> {
    let mut rng = Lcg(1);
    // Random starts over d3's phyllotaxis radius; d3's own spiral needs
    // sin and cos, whose last bit differs between the ports' math libraries.
    let spread = 10.0 * (n as f64).sqrt();
    let mut p: Vec<(f64, f64)> = (0..n)
        .map(|_| {
            let x = (rng.next() * 2.0 - 1.0) * spread;
            let y = (rng.next() * 2.0 - 1.0) * spread;
            (x, y)
        })
        .collect();
    let mut v = vec![(0.0, 0.0); n];

    // d3's link defaults: a link pulls less on a node with many links, and
    // moves the less-connected end more.
    let mut degree = vec![0.0; n];
    for &(s, t) in edges {
        degree[s] += 1.0;
        degree[t] += 1.0;
    }
    let strength: Vec<f64> = edges
        .iter()
        .map(|&(s, t)| 1.0 / f64::min(degree[s], degree[t]))
        .collect();
    let bias: Vec<f64> = edges
        .iter()
        .map(|&(s, t)| degree[s] / (degree[s] + degree[t]))
        .collect();

    let mut tree = Quadtree::default();
    let mut alpha = 1.0;
    for _ in 0..TICKS {
        alpha -= alpha * ALPHA_DECAY;
        for (k, &(s, t)) in edges.iter().enumerate() {
            let mut x = p[t].0 + v[t].0 - p[s].0 - v[s].0;
            let mut y = p[t].1 + v[t].1 - p[s].1 - v[s].1;
            if x == 0.0 {
                x = jiggle(&mut rng);
            }
            if y == 0.0 {
                y = jiggle(&mut rng);
            }
            let d = (x * x + y * y).sqrt();
            let l = (d - DISTANCE) / d * alpha * strength[k];
            x *= l;
            y *= l;
            let b = bias[k];
            v[t].0 -= x * b;
            v[t].1 -= y * b;
            v[s].0 += x * (1.0 - b);
            v[s].1 += y * (1.0 - b);
        }
        tree.many_body(&p, &mut v, alpha, &mut rng);
        for i in 0..n {
            v[i].0 -= p[i].0 * GRAVITY * alpha;
            v[i].1 -= p[i].1 * GRAVITY * alpha;
            v[i].0 *= VELOCITY_KEEP;
            v[i].1 *= VELOCITY_KEEP;
            p[i].0 += v[i].0;
            p[i].1 += v[i].1;
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
    }

    #[test]
    fn clusters_stay_together_and_apart() {
        // Two triangles joined by one bridge (2–3): the reason to draw a
        // network at all is that this structure shows.
        let e = [(0, 1), (1, 2), (2, 0), (3, 4), (4, 5), (5, 3), (2, 3)];
        let p = force(6, &e);
        let within = (dist(p[0], p[1]) + dist(p[3], p[4])) / 2.0;
        let across = (dist(p[0], p[4]) + dist(p[1], p[5])) / 2.0;
        assert!(across > 1.5 * within, "{within} {across}");
    }

    #[test]
    fn no_two_nodes_land_on_each_other() {
        // A star: every leaf is pulled to the same hub, only repulsion keeps
        // them apart.
        let e: Vec<(usize, usize)> = (1..12).map(|i| (0, i)).collect();
        let p = force(12, &e);
        for i in 0..12 {
            for j in i + 1..12 {
                assert!(dist(p[i], p[j]) > 5.0, "{i} {j}");
            }
        }
    }

    #[test]
    fn separate_components_do_not_drift_away() {
        let p = force(6, &[(0, 1), (2, 3), (4, 5)]);
        for q in p.iter() {
            assert!(q.0.abs() < 150.0 && q.1.abs() < 150.0, "{q:?}");
        }
    }

    #[test]
    fn linked_nodes_settle_near_the_rest_length() {
        let p = force(2, &[(0, 1)]);
        let d = dist(p[0], p[1]);
        assert!(d > 20.0 && d < 60.0, "{d}");
    }

    /// Every pair summed exactly, as the layout did before Barnes–Hut.
    fn exact(p: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut v = vec![(0.0, 0.0); p.len()];
        for i in 0..p.len() {
            for j in 0..p.len() {
                if i != j {
                    let (x, y) = (p[j].0 - p[i].0, p[j].1 - p[i].1);
                    let mut l = x * x + y * y;
                    if l < 1.0 {
                        l = l.sqrt();
                    }
                    v[i].0 += x * CHARGE / l;
                    v[i].1 += y * CHARGE / l;
                }
            }
        }
        v
    }

    #[test]
    fn the_tree_pushes_about_as_hard_as_every_pair() {
        // Clustered like a laid-out graph: a few dense blobs and a sparse
        // field, where far cells stand in for many nodes at once.
        let mut rng = Lcg(7);
        let p: Vec<(f64, f64)> = (0..600)
            .map(|i| {
                let (cx, cy, s) =
                    [(0.0, 0.0, 40.0), (150.0, 30.0, 20.0), (-90.0, 120.0, 10.0)][i % 3];
                let spread = if i % 5 == 0 { 300.0 } else { s };
                (
                    cx + (rng.next() - 0.5) * spread,
                    cy + (rng.next() - 0.5) * spread,
                )
            })
            .collect();
        let want = exact(&p);
        let mut got = vec![(0.0, 0.0); p.len()];
        Quadtree::default().many_body(&p, &mut got, 1.0, &mut Lcg(1));
        let norm = |a: (f64, f64)| (a.0 * a.0 + a.1 * a.1).sqrt();
        let mut errs: Vec<f64> = want
            .iter()
            .zip(&got)
            .map(|(&w, &g)| norm((g.0 - w.0, g.1 - w.1)) / norm(w))
            .collect();
        errs.sort_by(f64::total_cmp);
        let (median, p95) = (errs[errs.len() / 2], errs[errs.len() * 95 / 100]);
        // θ = 0.9 measured about 1.4% and 6.9%.
        assert!(median < 0.03 && p95 < 0.12, "median {median}, 95th {p95}");
    }

    // fb20261225a: the Go port drew big networks up to 0.01 px off this one on
    // arm64. The ports promise the same chart, so both pin the same hash of
    // the same graph.
    #[test]
    fn regression_fb20261225a_big_networks_land_where_go_puts_them() {
        let e: Vec<(usize, usize)> = (1..2000)
            .flat_map(|i| [(i, i * 7919 % i), (i, (i * 31 + 7) % 2000)])
            .collect();
        let mut h = 14_695_981_039_346_656_037_u64;
        for q in force(2000, &e).iter() {
            for c in [q.0, q.1] {
                h = (h ^ c.to_bits()).wrapping_mul(1_099_511_628_211);
            }
        }
        assert_eq!(h, 0x4b4a_bbd1_d652_120c, "{h:#x}");
    }

    #[test]
    fn a_layout_is_remembered_only_for_the_same_graph() {
        let path = [(0, 1), (1, 2), (2, 3)];
        let first = force(4, &path);
        assert_ne!(*force(4, &[(0, 1), (0, 2), (0, 3)]), *first);
        assert_eq!(force(5, &path).len(), 5);
        for i in 0..=MAX_RECENT {
            force(i + 2, &[(0, i + 1)]);
        }
        assert!(RECENT.lock().unwrap().len() <= MAX_RECENT);
        assert_eq!(*force(4, &path), *first);
    }
}
