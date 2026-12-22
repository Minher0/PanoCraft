//! Minimum cut of a graph (Boykov and Kolmogorov, "An experimental comparison of
//! min-cut/max-flow algorithms", 2004): two search trees, grown from the source
//! and from the sink, kept from one path to the next. Fast on grids.

use std::collections::VecDeque;

const NONE: u32 = u32::MAX;
const TERMINAL: u32 = u32::MAX - 1;
const ORPHAN: u32 = u32::MAX - 2;

#[derive(Clone, Copy)]
struct Node {
    first: u32,
    /// Arc towards the root of its tree.
    parent: u32,
    ts: u32,
    dist: u32,
    /// What is left to the source (> 0) or to the sink (< 0).
    cap: i32,
    sink: bool,
    queued: bool,
}

#[derive(Clone, Copy)]
struct Arc {
    head: u32,
    next: u32,
    cap: i32,
}

/// Arcs go by pairs: `a ^ 1` is the same one the other way.
pub struct Graph {
    nodes: Vec<Node>,
    arcs: Vec<Arc>,
    active: VecDeque<u32>,
    orphans: VecDeque<u32>,
    time: u32,
}

impl Graph {
    pub fn new(nodes: usize, arcs: usize) -> Graph {
        let node = Node { first: NONE, parent: NONE, ts: 0, dist: 0, cap: 0, sink: false, queued: false };
        Graph { nodes: vec![node; nodes], arcs: Vec::with_capacity(2 * arcs), active: VecDeque::new(), orphans: VecDeque::new(), time: 0 }
    }

    /// Cost of `node` on the side of the sink (negative: on that of the source).
    pub fn prefer(&mut self, node: usize, cost: i32) {
        self.nodes[node].cap += cost;
    }

    /// Cost of `a` on the side of the source while `b` is on that of the sink.
    pub fn link(&mut self, a: usize, b: usize, cost: i32) {
        let k = self.arcs.len() as u32;
        self.arcs.push(Arc { head: b as u32, next: self.nodes[a].first, cap: cost });
        self.arcs.push(Arc { head: a as u32, next: self.nodes[b].first, cap: 0 });
        self.nodes[a].first = k;
        self.nodes[b].first = k + 1;
    }

    /// Cuts the graph; then see [`Graph::at_sink`].
    pub fn cut(&mut self) {
        for i in 0..self.nodes.len() {
            let n = &mut self.nodes[i];
            if n.cap != 0 {
                n.sink = n.cap < 0;
                n.parent = TERMINAL;
                n.dist = 1;
                self.wake(i as u32);
            }
        }
        let mut current: Option<u32> = None;
        loop {
            let i = match current.take().filter(|&i| self.nodes[i as usize].parent != NONE) {
                Some(i) => i,
                None => {
                    let Some(i) = self.active.pop_front() else { break };
                    self.nodes[i as usize].queued = false;
                    if self.nodes[i as usize].parent == NONE {
                        continue;
                    }
                    i
                }
            };
            let bridge = self.grow(i);
            self.time += 1;
            if let Some(a) = bridge {
                current = Some(i);
                self.augment(a);
                while let Some(o) = self.orphans.pop_front() {
                    self.adopt(o);
                }
            }
        }
    }

    pub fn at_sink(&self, node: usize) -> bool {
        self.nodes[node].parent != NONE && self.nodes[node].sink
    }

    fn wake(&mut self, i: u32) {
        let n = &mut self.nodes[i as usize];
        if !n.queued {
            n.queued = true;
            self.active.push_back(i);
        }
    }

    /// Extends the tree of `i` to its neighbours; an arc from the tree of the
    /// source to that of the sink, when there is one.
    fn grow(&mut self, i: u32) -> Option<u32> {
        let me = self.nodes[i as usize];
        let mut a = me.first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            let open = if me.sink { self.arcs[(a ^ 1) as usize].cap } else { arc.cap };
            if open > 0 {
                let j = arc.head;
                let n = self.nodes[j as usize];
                if n.parent == NONE {
                    let n = &mut self.nodes[j as usize];
                    n.sink = me.sink;
                    n.parent = a ^ 1;
                    n.ts = me.ts;
                    n.dist = me.dist + 1;
                    self.wake(j);
                } else if n.sink != me.sink {
                    return Some(if me.sink { a ^ 1 } else { a });
                } else if n.ts <= me.ts && n.dist > me.dist {
                    // a shorter way to the root
                    let n = &mut self.nodes[j as usize];
                    n.parent = a ^ 1;
                    n.ts = me.ts;
                    n.dist = me.dist + 1;
                }
            }
            a = arc.next;
        }
        None
    }

    fn orphan(&mut self, i: u32, first: bool) {
        self.nodes[i as usize].parent = ORPHAN;
        if first { self.orphans.push_front(i) } else { self.orphans.push_back(i) }
    }

    fn augment(&mut self, bridge: u32) {
        let mut flow = self.arcs[bridge as usize].cap;
        let (from, to) = (self.arcs[(bridge ^ 1) as usize].head, self.arcs[bridge as usize].head);
        for (start, sink) in [(from, false), (to, true)] {
            let mut i = start;
            loop {
                let a = self.nodes[i as usize].parent;
                if a == TERMINAL {
                    break;
                }
                flow = flow.min(self.arcs[if sink { a } else { a ^ 1 } as usize].cap);
                i = self.arcs[a as usize].head;
            }
            flow = flow.min(self.nodes[i as usize].cap.abs());
        }
        self.arcs[bridge as usize].cap -= flow;
        self.arcs[(bridge ^ 1) as usize].cap += flow;
        for (start, sink) in [(from, false), (to, true)] {
            let mut i = start;
            loop {
                let a = self.nodes[i as usize].parent;
                if a == TERMINAL {
                    break;
                }
                let used = if sink { a } else { a ^ 1 };
                self.arcs[(used ^ 1) as usize].cap += flow;
                self.arcs[used as usize].cap -= flow;
                let next = self.arcs[a as usize].head;
                if self.arcs[used as usize].cap == 0 {
                    self.orphan(i, true);
                }
                i = next;
            }
            let n = &mut self.nodes[i as usize];
            n.cap += if sink { flow } else { -flow };
            if n.cap == 0 {
                self.orphan(i, true);
            }
        }
    }

    /// Finds a new parent for a node cut from its tree, or sets it free.
    fn adopt(&mut self, i: u32) {
        let sink = self.nodes[i as usize].sink;
        let open = |g: &Graph, a: u32| g.arcs[if sink { a } else { a ^ 1 } as usize].cap > 0;
        let (mut best, mut shortest) = (NONE, u32::MAX);
        let mut a = self.nodes[i as usize].first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            let n = self.nodes[arc.head as usize];
            if open(self, a) && n.sink == sink && n.parent != NONE {
                // does it still lead to the root?
                let (mut j, mut d) = (arc.head, 0u32);
                let rooted = loop {
                    let n = &mut self.nodes[j as usize];
                    if n.ts == self.time {
                        d += n.dist;
                        break true;
                    }
                    d += 1;
                    match n.parent {
                        TERMINAL => {
                            n.ts = self.time;
                            n.dist = 1;
                            break true;
                        }
                        ORPHAN | NONE => break false,
                        p => j = self.arcs[p as usize].head,
                    }
                };
                if rooted {
                    if d < shortest {
                        (best, shortest) = (a, d);
                    }
                    let mut j = arc.head;
                    while self.nodes[j as usize].ts != self.time {
                        let n = &mut self.nodes[j as usize];
                        n.ts = self.time;
                        n.dist = d;
                        d -= 1;
                        j = self.arcs[n.parent as usize].head;
                    }
                }
            }
            a = arc.next;
        }
        self.nodes[i as usize].parent = best;
        if best != NONE {
            self.nodes[i as usize].ts = self.time;
            self.nodes[i as usize].dist = shortest + 1;
            return;
        }
        let mut a = self.nodes[i as usize].first;
        while a != NONE {
            let arc = self.arcs[a as usize];
            let n = self.nodes[arc.head as usize];
            if n.sink == sink && n.parent != NONE {
                if open(self, a) {
                    self.wake(arc.head);
                }
                if n.parent < ORPHAN && self.arcs[n.parent as usize].head == i {
                    self.orphan(arc.head, false);
                }
            }
            a = arc.next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against every possible cut of small random graphs.
    #[test]
    fn is_the_cheapest_cut() {
        let mut seed = 7u32;
        let mut rnd = |n: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % n
        };
        for _ in 0..300 {
            let n = 2 + rnd(9) as usize;
            let alone: Vec<i32> = (0..n).map(|_| rnd(41) as i32 - 20).collect();
            let links: Vec<(usize, usize, i32)> = (0..rnd(30)).map(|_| (rnd(n as u32) as usize, rnd(n as u32) as usize, rnd(15) as i32)).filter(|l| l.0 != l.1).collect();
            let cost = |side: &dyn Fn(usize) -> bool| -> i32 {
                (0..n).filter(|&i| side(i)).map(|i| alone[i]).sum::<i32>() + links.iter().filter(|l| !side(l.0) && side(l.1)).map(|l| l.2).sum::<i32>()
            };
            let best = (0..1u32 << n).map(|m| cost(&|i| m >> i & 1 == 1)).min().unwrap();
            let mut g = Graph::new(n, links.len());
            alone.iter().enumerate().for_each(|(i, &c)| g.prefer(i, c));
            links.iter().for_each(|&(a, b, c)| g.link(a, b, c));
            g.cut();
            assert_eq!(cost(&|i| g.at_sink(i)), best);
        }
    }
}
