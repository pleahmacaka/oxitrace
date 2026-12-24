// ported from: datastructures/PlanarDelaunayTriangulation.java

use oxitrace_geometry::java::JavaRandom;
use oxitrace_geometry::{CRIT_INT, Point, Side};

const SHUFFLE_SEED: i64 = 99;

pub struct Corner {
    pub object: usize,
    pub point: Point,
}

struct Node {
    object: Option<usize>,
    point: Point,
}

struct Edge {
    start: usize,
    end: usize,
    left: Option<usize>,
    right: Option<usize>,
}

struct Triangle {
    edges: [usize; 3],
    children: Vec<usize>,
    is_left_of_edge: [bool; 3],
}

struct Triangulation {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    triangles: Vec<Triangle>,
    degenerate_edges: Vec<(usize, usize)>,
}

pub fn edge_lines(corners: &[Corner]) -> Vec<(usize, usize)> {
    let mut order: Vec<usize> = (0..corners.len()).collect();
    let mut random = JavaRandom::new(SHUFFLE_SEED);

    for i in (1..order.len()).rev() {
        order.swap(i, random.next_int(i as i32 + 1) as usize);
    }

    let mut triangulation = Triangulation::new(corners);

    for node in order {
        if let Some(triangle) = triangulation.locate(0, node) {
            triangulation.split(triangle, node);
        }
    }

    triangulation.into_edge_lines()
}

impl Triangulation {
    fn new(corners: &[Corner]) -> Triangulation {
        let bounding_points = [
            Point::new(CRIT_INT, 0),
            Point::new(0, CRIT_INT),
            Point::new(-CRIT_INT, -CRIT_INT),
        ];
        let first = corners.len();
        let nodes = corners
            .iter()
            .map(|corner| Node {
                object: Some(corner.object),
                point: corner.point.clone(),
            })
            .chain(bounding_points.map(|point| Node {
                object: None,
                point,
            }))
            .collect();

        let mut result = Triangulation {
            nodes,
            edges: Vec::new(),
            triangles: Vec::new(),
            degenerate_edges: Vec::new(),
        };

        let edges = [
            result.add_edge(first, first + 1),
            result.add_edge(first + 1, first + 2),
            result.add_edge(first + 2, first),
        ];
        let start = result.add_triangle(edges);

        for edge in edges {
            result.edges[edge].left = Some(start);
        }

        result.triangles[start].is_left_of_edge = [true; 3];

        result
    }

    fn add_edge(&mut self, start: usize, end: usize) -> usize {
        self.edges.push(Edge {
            start,
            end,
            left: None,
            right: None,
        });

        self.edges.len() - 1
    }

    fn add_triangle(&mut self, edges: [usize; 3]) -> usize {
        self.triangles.push(Triangle {
            edges,
            children: Vec::new(),
            is_left_of_edge: [false; 3],
        });

        self.triangles.len() - 1
    }

    fn insert(&mut self, triangle: usize, parent: usize) {
        self.triangles[triangle].is_left_of_edge = self.triangles[triangle]
            .edges
            .map(|edge| self.is_left(edge, triangle));
        self.triangles[parent].children.push(triangle);
    }

    fn is_left(&self, edge: usize, triangle: usize) -> bool {
        self.edges[edge].left == Some(triangle)
    }

    fn replace_side(&mut self, edge: usize, old: usize, new: usize) {
        if self.is_left(edge, old) {
            self.edges[edge].left = Some(new);
        } else {
            self.edges[edge].right = Some(new);
        }
    }

    fn side_of(&self, node: usize, start: usize, end: usize) -> Side {
        self.nodes[node]
            .point
            .side_of(&self.nodes[start].point, &self.nodes[end].point)
    }

    fn side_of_edge(&self, node: usize, edge: usize) -> Side {
        self.side_of(node, self.edges[edge].start, self.edges[edge].end)
    }

    fn contains(&self, triangle: usize, node: usize) -> bool {
        let triangle = &self.triangles[triangle];

        triangle
            .edges
            .iter()
            .zip(triangle.is_left_of_edge)
            .all(|(&edge, is_left)| {
                let outside = if is_left {
                    Side::OnTheRight
                } else {
                    Side::OnTheLeft
                };

                self.side_of_edge(node, edge) != outside
            })
    }

    fn locate(&self, triangle: usize, node: usize) -> Option<usize> {
        let children = &self.triangles[triangle].children;

        if children.is_empty() {
            return Some(triangle);
        }

        children
            .iter()
            .filter(|&&child| self.contains(child, node))
            .find_map(|&child| self.locate(child, node))
    }

    fn first_corner(&self, triangle: usize, index: usize) -> usize {
        let edge = self.triangles[triangle].edges[index];

        if self.is_left(edge, triangle) {
            self.edges[edge].start
        } else {
            self.edges[edge].end
        }
    }

    fn index_of(&self, triangle: usize, edge: usize) -> Option<usize> {
        self.triangles[triangle]
            .edges
            .iter()
            .position(|&e| e == edge)
    }

    fn opposite_corner(&self, triangle: usize, edge: usize) -> Option<usize> {
        let index = self.index_of(triangle, edge)?;
        let next = self.triangles[triangle].edges[(index + 1) % 3];

        Some(if self.is_left(next, triangle) {
            self.edges[next].end
        } else {
            self.edges[next].start
        })
    }

    fn common_corner(&self, edge: usize, other: usize) -> Option<usize> {
        let other = &self.edges[other];

        [self.edges[edge].start, self.edges[edge].end]
            .into_iter()
            .find(|&node| node == other.start || node == other.end)
    }

    fn split(&mut self, triangle: usize, node: usize) {
        let edges = self.triangles[triangle].edges;
        let mut containing = None;

        for edge in edges {
            let (start, end) = (self.edges[edge].start, self.edges[edge].end);
            let side = if self.is_left(edge, triangle) {
                self.side_of(node, start, end)
            } else {
                self.side_of(node, end, start)
            };

            match (side, containing) {
                (Side::OnTheRight, _) => return,
                (Side::Collinear, Some(other)) => {
                    if let Some(common) = self.common_corner(edge, other)
                        && self.nodes[common].object.is_some()
                        && self.nodes[common].object != self.nodes[node].object
                    {
                        self.degenerate_edges.push((node, common));
                    }

                    return;
                }
                (Side::Collinear, None) => containing = Some(edge),
                (Side::OnTheLeft, _) => {}
            }
        }

        let Some(containing) = containing else {
            self.split_at_inner_point(triangle, node);

            for edge in edges {
                self.legalize(node, edge);
            }

            return;
        };

        let neighbour = if self.is_left(containing, triangle) {
            self.edges[containing].right
        } else {
            self.edges[containing].left
        };
        let Some(neighbour) = neighbour else {
            return;
        };
        let neighbour_edges = self.triangles[neighbour].edges;

        if !self.split_at_border_point(triangle, neighbour, node) {
            return;
        }

        for edge in edges.into_iter().chain(neighbour_edges) {
            if edge != containing {
                self.legalize(node, edge);
            }
        }
    }

    fn split_at_inner_point(&mut self, triangle: usize, node: usize) {
        let outer = self.triangles[triangle].edges;
        let corners = [0, 1, 2].map(|i| self.first_corner(triangle, i));
        let from_second = self.add_edge(corners[1], node);
        let to_first = self.add_edge(node, corners[0]);
        let from_third = self.add_edge(corners[2], node);
        let first = self.add_triangle([outer[0], from_second, to_first]);
        let second = self.add_triangle([outer[1], from_third, from_second]);
        let third = self.add_triangle([outer[2], to_first, from_third]);
        let created = [first, second, third];

        for (edge, new) in outer.into_iter().zip(created) {
            self.replace_side(edge, triangle, new);
        }

        self.set_sides(from_second, first, second);
        self.set_sides(from_third, second, third);
        self.set_sides(to_first, first, third);

        for new in created {
            self.insert(new, triangle);
        }
    }

    fn set_sides(&mut self, edge: usize, left: usize, right: usize) {
        self.edges[edge].left = Some(left);
        self.edges[edge].right = Some(right);
    }

    fn touching_edge(&self, triangle: usize, node: usize) -> Option<usize> {
        self.triangles[triangle]
            .edges
            .iter()
            .rposition(|&edge| self.side_of_edge(node, edge) == Side::Collinear)
    }

    fn split_at_border_point(&mut self, triangle: usize, neighbour: usize, node: usize) -> bool {
        let (Some(index), Some(neighbour_index)) = (
            self.touching_edge(triangle, node),
            self.touching_edge(neighbour, node),
        ) else {
            return false;
        };
        let edges = self.triangles[triangle].edges;
        let neighbour_edges = self.triangles[neighbour].edges;
        let touching = edges[index];

        if touching != neighbour_edges[neighbour_index] {
            return false;
        }

        let (touching_start, touching_end) = if self.is_left(touching, triangle) {
            (self.edges[touching].start, self.edges[touching].end)
        } else {
            (self.edges[touching].end, self.edges[touching].start)
        };
        let first_common = self.add_edge(touching_start, node);
        let second_common = self.add_edge(node, touching_end);

        let previous = edges[(index + 2) % 3];
        let next = edges[(index + 1) % 3];
        let previous_corner = self.first_corner(triangle, (index + 2) % 3);
        let splitting = self.add_edge(node, previous_corner);

        let neighbour_previous = neighbour_edges[(neighbour_index + 2) % 3];
        let neighbour_next = neighbour_edges[(neighbour_index + 1) % 3];
        let neighbour_corner = self.first_corner(neighbour, (neighbour_index + 2) % 3);
        let neighbour_splitting = self.add_edge(neighbour_corner, node);

        let first = self.add_triangle([previous, first_common, splitting]);
        let second = self.add_triangle([splitting, second_common, next]);
        let third = self.add_triangle([neighbour_splitting, first_common, neighbour_next]);
        let fourth = self.add_triangle([neighbour_previous, second_common, neighbour_splitting]);

        self.replace_side(previous, triangle, first);
        self.replace_side(next, triangle, second);
        self.replace_side(neighbour_next, neighbour, third);
        self.replace_side(neighbour_previous, neighbour, fourth);
        self.set_sides(splitting, first, second);
        self.set_sides(first_common, first, third);
        self.set_sides(second_common, second, fourth);
        self.set_sides(neighbour_splitting, third, fourth);

        self.insert(first, triangle);
        self.insert(second, triangle);
        self.insert(third, neighbour);
        self.insert(fourth, neighbour);

        true
    }

    fn legalize(&mut self, node: usize, edge: usize) {
        let (Some(left), Some(right)) = (self.edges[edge].left, self.edges[edge].right) else {
            return;
        };
        let (Some(left_corner), Some(right_corner)) = (
            self.opposite_corner(left, edge),
            self.opposite_corner(right, edge),
        ) else {
            return;
        };
        let point = |node: usize| self.nodes[node].point.to_float();

        if !point(right_corner).inside_circle(
            point(self.edges[edge].start),
            point(left_corner),
            point(self.edges[edge].end),
        ) {
            return;
        }

        let changed = if left_corner == node {
            right
        } else if right_corner == node {
            left
        } else {
            return;
        };

        self.flip(edge, [left, right], [left_corner, right_corner]);

        for other in self.triangles[changed].edges {
            if other != edge {
                self.legalize(node, other);
            }
        }
    }

    fn flip(&mut self, edge: usize, [left, right]: [usize; 2], corners: [usize; 2]) {
        let (Some(left_index), Some(right_index)) =
            (self.index_of(left, edge), self.index_of(right, edge))
        else {
            return;
        };
        let left_edges = self.triangles[left].edges;
        let right_edges = self.triangles[right].edges;
        let left_previous = left_edges[(left_index + 2) % 3];
        let left_next = left_edges[(left_index + 1) % 3];
        let right_previous = right_edges[(right_index + 2) % 3];
        let right_next = right_edges[(right_index + 1) % 3];

        let flipped = self.add_edge(corners[1], corners[0]);
        let new_left = self.add_triangle([flipped, left_previous, right_next]);
        let new_right = self.add_triangle([flipped, right_previous, left_next]);

        self.set_sides(flipped, new_left, new_right);
        self.replace_side(left_previous, left, new_left);
        self.replace_side(right_next, right, new_left);
        self.replace_side(right_previous, right, new_right);
        self.replace_side(left_next, left, new_right);

        for parent in [left, right] {
            self.insert(new_left, parent);
            self.insert(new_right, parent);
        }
    }

    fn into_edge_lines(self) -> Vec<(usize, usize)> {
        let mut leaf_edges: Vec<usize> = self
            .triangles
            .iter()
            .filter(|triangle| triangle.children.is_empty())
            .flat_map(|triangle| triangle.edges)
            .collect();
        leaf_edges.sort_unstable();
        leaf_edges.dedup();

        let has_objects = |edge: &Edge| {
            self.nodes[edge.start].object.is_some() && self.nodes[edge.end].object.is_some()
        };
        let lines = leaf_edges
            .into_iter()
            .map(|index| &self.edges[index])
            .filter(|edge| has_objects(edge))
            .map(|edge| (edge.start, edge.end));

        self.degenerate_edges.iter().copied().chain(lines).collect()
    }
}
