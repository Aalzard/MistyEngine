//! A bounding volume hierarchy over a mesh's triangles for the mesh SDF bake
//! ([`super::mesh_sdf::bake`]): the closest triangle to a point in O(log n) instead of a scan
//! of every triangle, and the generalised winding number by the fast winding number method
//! (Barill et al. 2018): a node far enough from the point counts as one dipole (its triangles'
//! summed area vector at their area-weighted centre); near nodes are opened, down to exact
//! solid angles in the leaves.
//!
//! The brute force bake cost (voxels × triangles) made MeadowDemo's first open keep every
//! core busy for minutes: one dense rock (82k triangles) was ~80 s of CPU. With the tree the
//! same rock bakes in well under a second of CPU.

use glam::Vec3;

/// Triangles per leaf (at most).
const LEAF: usize = 8;
/// A node at least this many times its radius away from the point counts as one dipole.
/// Larger is more exact and slower; 2 is the paper's choice, the sign only needs the winding
/// number on the right side of 0.5.
const BETA: f32 = 2.5;

struct Node {
    lo: Vec3,
    hi: Vec3,
    /// Area-weighted centre of the node's triangles and the farthest vertex from it.
    center: Vec3,
    radius: f32,
    /// Sum of the triangles' area vectors (½ (b − a) × (c − a)).
    area: Vec3,
    /// Leaf: triangles `first..first + count`; inner node: children `first` and `first + 1`.
    first: u32,
    count: u32,
}

pub struct Bvh {
    nodes: Vec<Node>,
    tris: Vec<[Vec3; 3]>,
}

impl Bvh {
    pub fn new(tris: &[[Vec3; 3]]) -> Self {
        let mut bvh = Self {
            nodes: Vec::with_capacity(2 * tris.len() / LEAF + 1),
            tris: tris.to_vec(),
        };
        if tris.is_empty() {
            return bvh;
        }
        let mut centroids: Vec<Vec3> = tris.iter().map(|t| (t[0] + t[1] + t[2]) / 3.0).collect();
        bvh.nodes.push(bvh.leaf(0, tris.len()));
        bvh.split(0, &mut centroids);
        bvh
    }

    /// A leaf over `tris[first..first + count]` with its bounds and dipole.
    fn leaf(&self, first: usize, count: usize) -> Node {
        let tris = &self.tris[first..first + count];
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        let (mut area, mut weighted, mut total) = (Vec3::ZERO, Vec3::ZERO, 0.0);
        for t in tris {
            for p in t {
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            let a = 0.5 * (t[1] - t[0]).cross(t[2] - t[0]);
            let len = a.length();
            area += a;
            weighted += (t[0] + t[1] + t[2]) / 3.0 * len;
            total += len;
        }
        let center = if total > 0.0 {
            weighted / total
        } else {
            (lo + hi) * 0.5
        };
        let radius = tris
            .iter()
            .flatten()
            .map(|p| p.distance(center))
            .fold(0.0, f32::max);
        Node {
            lo,
            hi,
            center,
            radius,
            area,
            first: first as u32,
            count: count as u32,
        }
    }

    /// Split node `i` (a leaf so far) at the median centroid of its longest axis, recursively.
    fn split(&mut self, i: usize, centroids: &mut [Vec3]) {
        let (first, count) = (self.nodes[i].first as usize, self.nodes[i].count as usize);
        if count <= LEAF {
            return;
        }
        let range = first..first + count;
        let (lo, hi) = centroids[range.clone()].iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(a, b), c| (a.min(*c), b.max(*c)),
        );
        let ext = hi - lo;
        let axis = if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        };
        // Sort the node's triangles (and centroids) by the axis, then halve.
        let mut order: Vec<usize> = range.clone().collect();
        order.sort_by(|&a, &b| centroids[a][axis].total_cmp(&centroids[b][axis]));
        let tris: Vec<[Vec3; 3]> = order.iter().map(|&k| self.tris[k]).collect();
        let cents: Vec<Vec3> = order.iter().map(|&k| centroids[k]).collect();
        self.tris[range.clone()].copy_from_slice(&tris);
        centroids[range].copy_from_slice(&cents);
        let half = count / 2;
        let left = self.nodes.len();
        let (l, r) = (
            self.leaf(first, half),
            self.leaf(first + half, count - half),
        );
        self.nodes.push(l);
        self.nodes.push(r);
        self.nodes[i].first = left as u32;
        self.nodes[i].count = 0;
        self.split(left, centroids);
        self.split(left + 1, centroids);
    }

    /// Squared distance from `p` to the closest triangle.
    pub fn distance_squared(&self, p: Vec3) -> f32 {
        let mut best = f32::MAX;
        if self.nodes.is_empty() {
            return best;
        }
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            if box_distance_squared(p, n.lo, n.hi) >= best {
                continue;
            }
            if n.count > 0 {
                let first = n.first as usize;
                for t in &self.tris[first..first + n.count as usize] {
                    best =
                        best.min(super::mesh_sdf::closest_on_triangle(p, *t).distance_squared(p));
                }
            } else {
                let (a, b) = (n.first as usize, n.first as usize + 1);
                let (na, nb) = (&self.nodes[a], &self.nodes[b]);
                let (da, db) = (
                    box_distance_squared(p, na.lo, na.hi),
                    box_distance_squared(p, nb.lo, nb.hi),
                );
                // The nearer child last: popped first.
                if da < db {
                    stack.extend([b, a]);
                } else {
                    stack.extend([a, b]);
                }
            }
        }
        best
    }

    /// Generalised winding number at `p` (sum of solid angles / 4π), far nodes approximated.
    pub fn winding(&self, p: Vec3) -> f32 {
        if self.nodes.is_empty() {
            return 0.0;
        }
        let mut sum = 0.0;
        let mut stack = vec![0usize];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            let d = n.center - p;
            let r = d.length();
            if r > BETA * n.radius {
                sum += d.dot(n.area) / (r * r * r);
            } else if n.count > 0 {
                let first = n.first as usize;
                for t in &self.tris[first..first + n.count as usize] {
                    sum += super::mesh_sdf::solid_angle(p, *t);
                }
            } else {
                stack.extend([n.first as usize, n.first as usize + 1]);
            }
        }
        sum / (4.0 * std::f32::consts::PI)
    }
}

fn box_distance_squared(p: Vec3, lo: Vec3, hi: Vec3) -> f32 {
    let d = (lo - p).max(p - hi).max(Vec3::ZERO);
    d.length_squared()
}
