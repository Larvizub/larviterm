//! Árbol de paneles divididos. Lógica pura, sin dependencias de la interfaz.
//!
//! Cada nodo es una hoja (un panel) o una división n-aria con pesos. El cálculo
//! de rectángulos vive aquí para que el dibujo, el arrastre de divisores y la
//! navegación direccional compartan exactamente la misma geometría.

use serde::{Deserialize, Serialize};

pub type PaneId = u64;

/// Fracción mínima que puede ocupar un panel dentro de su división.
const MIN_FRACTION: f32 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Los hijos se colocan uno junto al otro (izquierda → derecha).
    Horizontal,
    /// Los hijos se apilan (arriba → abajo).
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Node {
    Leaf {
        pane: PaneId,
    },
    Split {
        axis: Axis,
        children: Vec<Node>,
        weights: Vec<f32>,
    },
}

/// Divisor arrastrable entre `index` e `index + 1` de la división en `path`.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub path: Vec<usize>,
    pub index: usize,
    pub axis: Axis,
    pub rect: Rect,
}

#[derive(Debug, Default)]
pub struct Layout {
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Columns(usize),
    Rows(usize),
    Grid,
    MainStack,
}

impl Preset {
    pub fn pane_count(self) -> usize {
        match self {
            Preset::Columns(n) | Preset::Rows(n) => n,
            Preset::Grid => 4,
            Preset::MainStack => 3,
        }
    }
}

impl Node {
    pub fn leaf(pane: PaneId) -> Self {
        Node::Leaf { pane }
    }

    fn even_split(axis: Axis, children: Vec<Node>) -> Self {
        let weights = vec![1.0 / children.len() as f32; children.len()];
        Node::Split {
            axis,
            children,
            weights,
        }
    }

    /// Construye una disposición predefinida. Si sobran paneles respecto al
    /// preajuste, se reparten en la última división para no perder ninguno.
    pub fn from_preset(preset: Preset, panes: &[PaneId]) -> Option<Self> {
        let leaves = |ids: &[PaneId]| ids.iter().copied().map(Node::leaf).collect::<Vec<_>>();
        match panes {
            [] => None,
            [only] => Some(Node::leaf(*only)),
            _ => Some(match preset {
                Preset::Columns(_) => Node::even_split(Axis::Horizontal, leaves(panes)),
                Preset::Rows(_) => Node::even_split(Axis::Vertical, leaves(panes)),
                Preset::Grid => {
                    let cols = (panes.len() as f32).sqrt().ceil() as usize;
                    let rows = panes
                        .chunks(cols)
                        .map(|row| match row {
                            [only] => Node::leaf(*only),
                            _ => Node::even_split(Axis::Horizontal, leaves(row)),
                        })
                        .collect::<Vec<_>>();
                    if rows.len() == 1 {
                        rows.into_iter().next().unwrap()
                    } else {
                        Node::even_split(Axis::Vertical, rows)
                    }
                }
                Preset::MainStack => {
                    let stack = match &panes[1..] {
                        [only] => Node::leaf(*only),
                        rest => Node::even_split(Axis::Vertical, leaves(rest)),
                    };
                    Node::Split {
                        axis: Axis::Horizontal,
                        children: vec![Node::leaf(panes[0]), stack],
                        weights: vec![0.6, 0.4],
                    }
                }
            }),
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_panes(&mut out);
        out
    }

    fn collect_panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf { pane } => out.push(*pane),
            Node::Split { children, .. } => children.iter().for_each(|c| c.collect_panes(out)),
        }
    }

    #[cfg(test)]
    pub fn contains(&self, target: PaneId) -> bool {
        self.panes().contains(&target)
    }

    /// Divide `target` colocando `new` a su derecha (horizontal) o debajo
    /// (vertical). Devuelve `false` si `target` no está en el árbol.
    pub fn split(&mut self, target: PaneId, axis: Axis, new: PaneId) -> bool {
        match self {
            Node::Leaf { pane } if *pane == target => {
                *self = Node::even_split(axis, vec![Node::leaf(target), Node::leaf(new)]);
                true
            }
            Node::Leaf { .. } => false,
            Node::Split {
                axis: own,
                children,
                weights,
            } => {
                // Si la división ya va en el mismo eje, se inserta como hermano
                // en lugar de anidar: así tres columnas son realmente iguales.
                if *own == axis
                    && let Some(i) = children
                        .iter()
                        .position(|c| matches!(c, Node::Leaf { pane } if *pane == target))
                {
                    let half = weights[i] / 2.0;
                    weights[i] = half;
                    weights.insert(i + 1, half);
                    children.insert(i + 1, Node::leaf(new));
                    return true;
                }
                children.iter_mut().any(|c| c.split(target, axis, new))
            }
        }
    }

    /// Quita un panel. Devuelve `None` cuando el árbol queda vacío.
    pub fn remove(self, target: PaneId) -> Option<Node> {
        match self {
            Node::Leaf { pane } if pane == target => None,
            leaf @ Node::Leaf { .. } => Some(leaf),
            Node::Split {
                axis,
                children,
                weights,
            } => {
                let mut kept = Vec::new();
                let mut kept_weights = Vec::new();
                for (child, weight) in children.into_iter().zip(weights) {
                    let Some(child) = child.remove(target) else {
                        continue;
                    };
                    match child {
                        // Aplana divisiones que quedaron en el mismo eje.
                        Node::Split {
                            axis: inner,
                            children: grand,
                            weights: gw,
                        } if inner == axis => {
                            kept_weights.extend(gw.iter().map(|w| w * weight));
                            kept.extend(grand);
                        }
                        other => {
                            kept.push(other);
                            kept_weights.push(weight);
                        }
                    }
                }
                match kept.len() {
                    0 => None,
                    1 => kept.pop(),
                    _ => {
                        normalize(&mut kept_weights);
                        Some(Node::Split {
                            axis,
                            children: kept,
                            weights: kept_weights,
                        })
                    }
                }
            }
        }
    }

    /// Intercambia de posición dos paneles.
    pub fn swap(&mut self, a: PaneId, b: PaneId) {
        match self {
            Node::Leaf { pane } if *pane == a => *pane = b,
            Node::Leaf { pane } if *pane == b => *pane = a,
            Node::Leaf { .. } => {}
            Node::Split { children, .. } => children.iter_mut().for_each(|c| c.swap(a, b)),
        }
    }

    pub fn equalize(&mut self) {
        if let Node::Split {
            children, weights, ..
        } = self
        {
            weights.fill(1.0 / children.len() as f32);
            children.iter_mut().for_each(Node::equalize);
        }
    }

    /// Iguala los hijos directos de la división en `path`.
    pub fn equalize_at(&mut self, path: &[usize]) {
        let Node::Split {
            children, weights, ..
        } = self
        else {
            return;
        };
        match path.split_first() {
            None => weights.fill(1.0 / children.len() as f32),
            Some((first, rest)) => {
                if let Some(child) = children.get_mut(*first) {
                    child.equalize_at(rest);
                }
            }
        }
    }

    /// Mueve un divisor `delta` (fracción del tamaño de su división).
    pub fn resize(&mut self, path: &[usize], index: usize, delta: f32) {
        let Node::Split {
            children, weights, ..
        } = self
        else {
            return;
        };
        if let Some((first, rest)) = path.split_first() {
            if let Some(child) = children.get_mut(*first) {
                child.resize(rest, index, delta);
            }
            return;
        }
        if index + 1 >= weights.len() {
            return;
        }
        let total = weights[index] + weights[index + 1];
        let min = MIN_FRACTION.min(total / 2.0);
        let first = (weights[index] + delta).clamp(min, total - min);
        weights[index] = first;
        weights[index + 1] = total - first;
    }

    /// Agranda o encoge el panel moviendo el divisor más cercano en ese eje.
    pub fn nudge(&mut self, target: PaneId, direction: Direction, amount: f32) -> bool {
        let Node::Split {
            axis,
            children,
            weights,
        } = self
        else {
            return false;
        };
        let Some(i) = children.iter().position(|c| c.panes().contains(&target)) else {
            return false;
        };
        if children[i].nudge(target, direction, amount) {
            return true;
        }
        let matches_axis = matches!(
            (direction, *axis),
            (Direction::Left | Direction::Right, Axis::Horizontal)
                | (Direction::Up | Direction::Down, Axis::Vertical)
        );
        if !matches_axis {
            return false;
        }
        let sign = match direction {
            Direction::Right | Direction::Down => 1.0,
            Direction::Left | Direction::Up => -1.0,
        };
        let index = if i + 1 < weights.len() { i } else { i - 1 };
        self.resize(&[], index, sign * amount);
        true
    }

    pub fn layout(&self, area: Rect, gap: f32) -> Layout {
        let mut out = Layout::default();
        self.layout_into(area, gap, &mut Vec::new(), &mut out);
        out
    }

    fn layout_into(&self, area: Rect, gap: f32, path: &mut Vec<usize>, out: &mut Layout) {
        match self {
            Node::Leaf { pane } => out.panes.push((*pane, area)),
            Node::Split {
                axis,
                children,
                weights,
            } => {
                let total: f32 = weights.iter().sum();
                let extent = match axis {
                    Axis::Horizontal => area.w,
                    Axis::Vertical => area.h,
                };
                let usable = (extent - gap * (children.len() - 1) as f32).max(0.0);
                let mut offset = 0.0;
                for (i, (child, weight)) in children.iter().zip(weights).enumerate() {
                    let len = usable * weight / total;
                    let rect = match axis {
                        Axis::Horizontal => Rect::new(area.x + offset, area.y, len, area.h),
                        Axis::Vertical => Rect::new(area.x, area.y + offset, area.w, len),
                    };
                    path.push(i);
                    child.layout_into(rect, gap, path, out);
                    path.pop();
                    offset += len;
                    if i + 1 < children.len() {
                        out.dividers.push(Divider {
                            path: path.clone(),
                            index: i,
                            axis: *axis,
                            rect: match axis {
                                Axis::Horizontal => Rect::new(area.x + offset, area.y, gap, area.h),
                                Axis::Vertical => Rect::new(area.x, area.y + offset, area.w, gap),
                            },
                        });
                        offset += gap;
                    }
                }
            }
        }
    }

    /// Tamaño en píxeles de la división situada en `path`, a lo largo de su eje.
    pub fn split_extent(&self, path: &[usize], area: Rect, gap: f32) -> Option<f32> {
        let Node::Split {
            axis,
            children,
            weights,
        } = self
        else {
            return None;
        };
        let extent = match axis {
            Axis::Horizontal => area.w,
            Axis::Vertical => area.h,
        };
        let usable = (extent - gap * (children.len() - 1) as f32).max(0.0);
        let Some((first, rest)) = path.split_first() else {
            return Some(usable);
        };
        let total: f32 = weights.iter().sum();
        let len = usable * weights.get(*first)? / total;
        let sub = match axis {
            Axis::Horizontal => Rect::new(area.x, area.y, len, area.h),
            Axis::Vertical => Rect::new(area.x, area.y, area.w, len),
        };
        children.get(*first)?.split_extent(rest, sub, gap)
    }

    /// Panel vecino en una dirección: el más cercano que se solape en el otro eje.
    pub fn neighbor(&self, from: PaneId, direction: Direction) -> Option<PaneId> {
        let layout = self.layout(Rect::new(0.0, 0.0, 1000.0, 1000.0), 0.0);
        let (_, origin) = *layout.panes.iter().find(|(id, _)| *id == from)?;
        const EPS: f32 = 0.5;
        layout
            .panes
            .iter()
            .filter(|(id, _)| *id != from)
            .filter_map(|(id, r)| {
                let (distance, overlap) = match direction {
                    Direction::Left => (origin.x - r.right(), overlap_y(&origin, r)),
                    Direction::Right => (r.x - origin.right(), overlap_y(&origin, r)),
                    Direction::Up => (origin.y - r.bottom(), overlap_x(&origin, r)),
                    Direction::Down => (r.y - origin.bottom(), overlap_x(&origin, r)),
                };
                (distance > -EPS && overlap > EPS).then_some((*id, distance, overlap))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(id, ..)| id)
    }

    /// Sustituye los identificadores de panel (al restaurar una sesión).
    pub fn map_panes(self, f: &mut impl FnMut(PaneId) -> PaneId) -> Node {
        match self {
            Node::Leaf { pane } => Node::leaf(f(pane)),
            Node::Split {
                axis,
                children,
                weights,
            } => Node::Split {
                axis,
                children: children.into_iter().map(|c| c.map_panes(f)).collect(),
                weights,
            },
        }
    }

    /// Comprueba la coherencia de un árbol leído de disco.
    pub fn is_valid(&self) -> bool {
        match self {
            Node::Leaf { .. } => true,
            Node::Split {
                children, weights, ..
            } => {
                children.len() >= 2
                    && children.len() == weights.len()
                    && weights.iter().all(|w| w.is_finite() && *w > 0.0)
                    && children.iter().all(Node::is_valid)
            }
        }
    }
}

fn overlap_x(a: &Rect, b: &Rect) -> f32 {
    a.right().min(b.right()) - a.x.max(b.x)
}

fn overlap_y(a: &Rect, b: &Rect) -> f32 {
    a.bottom().min(b.bottom()) - a.y.max(b.y)
}

fn normalize(weights: &mut [f32]) {
    let total: f32 = weights.iter().sum();
    if total > 0.0 {
        weights.iter_mut().for_each(|w| *w /= total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weights(node: &Node) -> &[f32] {
        match node {
            Node::Split { weights, .. } => weights,
            _ => panic!("se esperaba una división"),
        }
    }

    #[test]
    fn split_same_axis_inserts_sibling() {
        let mut n = Node::leaf(1);
        assert!(n.split(1, Axis::Horizontal, 2));
        assert!(n.split(2, Axis::Horizontal, 3));
        assert_eq!(n.panes(), vec![1, 2, 3]);
        assert_eq!(weights(&n), &[0.5, 0.25, 0.25]);
        n.equalize();
        assert!(weights(&n).iter().all(|w| (w - 1.0 / 3.0).abs() < 1e-6));
    }

    #[test]
    fn split_other_axis_nests() {
        let mut n = Node::leaf(1);
        n.split(1, Axis::Horizontal, 2);
        n.split(2, Axis::Vertical, 3);
        assert_eq!(n.panes(), vec![1, 2, 3]);
        assert_eq!(
            n.layout(Rect::new(0., 0., 100., 100.), 0.).dividers.len(),
            2
        );
        assert!(!n.split(99, Axis::Vertical, 4));
    }

    #[test]
    fn remove_collapses_and_flattens() {
        // [1 | [2 / [3 | 4]]]  →  al quitar 2 debe quedar [1 | 3 | 4]
        let mut n = Node::leaf(1);
        n.split(1, Axis::Horizontal, 2);
        n.split(2, Axis::Vertical, 3);
        n.split(3, Axis::Horizontal, 4);
        let n = n.remove(2).unwrap();
        assert_eq!(n.panes(), vec![1, 3, 4]);
        assert_eq!(weights(&n).len(), 3);
        assert!((weights(&n).iter().sum::<f32>() - 1.0).abs() < 1e-6);
        let n = n.remove(3).unwrap().remove(4).unwrap();
        assert_eq!(n, Node::leaf(1));
        assert!(n.remove(1).is_none());
    }

    #[test]
    fn layout_fills_area_without_overlap() {
        let n = Node::from_preset(Preset::Grid, &[1, 2, 3, 4]).unwrap();
        let l = n.layout(Rect::new(10., 20., 406., 206.), 6.);
        assert_eq!(l.panes.len(), 4);
        assert_eq!(l.dividers.len(), 3);
        let area: f32 = l.panes.iter().map(|(_, r)| r.w * r.h).sum();
        assert!((area - 400. * 200.).abs() < 1.0);
        assert_eq!(l.panes[3].1, Rect::new(216., 126., 200., 100.));
    }

    #[test]
    fn presets_keep_every_pane() {
        let ids: Vec<PaneId> = (1..=5).collect();
        for p in [
            Preset::Columns(2),
            Preset::Rows(3),
            Preset::Grid,
            Preset::MainStack,
        ] {
            let mut got = Node::from_preset(p, &ids).unwrap().panes();
            got.sort();
            assert_eq!(got, ids, "{p:?}");
        }
        assert!(Node::from_preset(Preset::Grid, &[]).is_none());
        assert_eq!(
            Node::from_preset(Preset::MainStack, &[7]),
            Some(Node::leaf(7))
        );
    }

    #[test]
    fn neighbors_follow_geometry() {
        let n = Node::from_preset(Preset::Grid, &[1, 2, 3, 4]).unwrap();
        assert_eq!(n.neighbor(1, Direction::Right), Some(2));
        assert_eq!(n.neighbor(1, Direction::Down), Some(3));
        assert_eq!(n.neighbor(4, Direction::Up), Some(2));
        assert_eq!(n.neighbor(4, Direction::Left), Some(3));
        assert_eq!(n.neighbor(1, Direction::Left), None);
    }

    #[test]
    fn resize_respects_minimum() {
        let mut n = Node::leaf(1);
        n.split(1, Axis::Horizontal, 2);
        n.resize(&[], 0, 0.2);
        assert!((weights(&n)[0] - 0.7).abs() < 1e-6);
        n.resize(&[], 0, 5.0);
        assert!((weights(&n)[1] - MIN_FRACTION).abs() < 1e-6);
        n.resize(&[], 7, 0.1); // índice inválido: no hace nada
        n.resize(&[3], 0, 0.1); // ruta inválida: no hace nada
    }

    #[test]
    fn nudge_moves_closest_divider() {
        let mut n = Node::leaf(1);
        n.split(1, Axis::Horizontal, 2);
        assert!(n.nudge(1, Direction::Right, 0.1));
        assert!((weights(&n)[0] - 0.6).abs() < 1e-6);
        assert!(n.nudge(2, Direction::Left, 0.1));
        assert!((weights(&n)[0] - 0.5).abs() < 1e-6);
        assert!(!n.nudge(1, Direction::Up, 0.1));
    }

    #[test]
    fn split_extent_matches_layout() {
        let n = Node::from_preset(Preset::MainStack, &[1, 2, 3]).unwrap();
        let area = Rect::new(0., 0., 1006., 506.);
        assert_eq!(n.split_extent(&[], area, 6.), Some(1000.));
        assert_eq!(n.split_extent(&[1], area, 6.), Some(500.));
        assert_eq!(n.split_extent(&[0], area, 6.), None);
    }

    #[test]
    fn swap_and_serde_roundtrip() {
        let mut n = Node::from_preset(Preset::MainStack, &[1, 2, 3]).unwrap();
        n.swap(1, 3);
        assert_eq!(n.panes(), vec![3, 2, 1]);
        assert!(n.contains(2));
        let json = serde_json::to_string(&n).unwrap();
        let back: Node = serde_json::from_str(&json).unwrap();
        assert_eq!(n, back);
        assert!(back.is_valid());
        let bad = Node::Split {
            axis: Axis::Vertical,
            children: vec![Node::leaf(1)],
            weights: vec![1.0],
        };
        assert!(!bad.is_valid());
    }
}
