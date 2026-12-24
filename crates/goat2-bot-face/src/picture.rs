// Parity-Pair: packages/bot-face/src/engine/picture.ts
//! The picture a client draws. The buffers are reused, so a steady face allocates nothing.

/// What a layer shows. Layers are drawn in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceLayerRole {
    /// Horns and ears behind the head.
    Back,
    /// The head.
    Body,
    /// Eyes and mouth.
    Eyes,
    /// Horns and ears in front of the head.
    Front,
    /// The highlight on parts that come toward the viewer.
    Near,
}

/// Closed contours that run clockwise on screen, so one nonzero fill joins them.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceLayer {
    pub role: FaceLayerRole,
    /// 0 to 1. Only the eyes and the highlight are ever below 1.
    pub opacity: f64,
    /// x, y, x, y, ... of every contour, one after the other, before the frame's transform.
    pub points: Vec<f32>,
    /// For each contour, the index of the point after its last one. Counts points, so half an index into `points`.
    pub ends: Vec<u16>,
}

impl FaceLayer {
    fn new(role: FaceLayerRole) -> Self {
        Self {
            role,
            opacity: 1.0,
            points: Vec::new(),
            ends: Vec::new(),
        }
    }

    fn clear(&mut self) {
        self.points.clear();
        self.ends.clear();
    }

    pub(crate) fn add(&mut self, x: f64, y: f64) {
        self.points.extend([x as f32, y as f32]);
    }

    /// Whether the way from the last point to this one goes back along the way to the last point.
    pub(crate) fn turns_back(&self, x: f64, y: f64) -> bool {
        let Some([before_x, before_y, last_x, last_y]) = self.points.last_chunk().copied() else {
            return false;
        };
        let [before_x, before_y] = [before_x, before_y].map(f64::from);
        let [last_x, last_y] = [last_x, last_y].map(f64::from);
        (last_x - before_x) * (x - last_x) + (last_y - before_y) * (y - last_y) < 0.0
    }

    /// The points added since the last contour ended.
    fn open_contour(&mut self) -> &mut [[f32; 2]] {
        let start = self.ends.last().map_or(0, |&end| usize::from(end));
        self.points
            .as_chunks_mut()
            .0
            .get_mut(start..)
            .unwrap_or_default()
    }

    /// Ends the contour and makes it run clockwise on screen.
    pub(crate) fn close(&mut self) {
        self.close_above(0.0);
    }

    /// Ends the contour like [Self::close], or forgets it when its area is below the least one.
    pub(crate) fn close_above(&mut self, least: f64) {
        let start = self.ends.last().map_or(0, |&end| usize::from(end));
        let contour = self.open_contour();
        let mut area = 0.0;
        let mut last = contour.last().copied().unwrap_or_default().map(f64::from);
        for point in contour.iter() {
            let point = point.map(f64::from);
            area += last[0] * point[1] - point[0] * last[1];
            last = point;
        }
        if area.abs() < 2.0 * least {
            self.points.truncate(start * 2);
            return;
        }
        if area < 0.0 {
            contour.reverse();
        }
        self.ends.push((self.points.len() / 2) as u16);
    }

    /// Copies the last contours of another layer.
    pub(crate) fn copy_last(&mut self, from: &Self, contours: usize) {
        let first = from.ends.len().saturating_sub(contours);
        let mut start = match first {
            0 => 0,
            _ => usize::from(from.ends[first - 1]),
        };
        for &end in &from.ends[first..] {
            let end = usize::from(end);
            self.points
                .extend_from_slice(&from.points[start * 2..end * 2]);
            self.ends.push((self.points.len() / 2) as u16);
            start = end;
        }
    }
}

/// One picture, in units of the "2 2 20 20" view box. A picture may leave the box. [crate::face_size_rule] has the
/// largest bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceFrame {
    /// SVG and canvas order: x' = a x + c y + e, y' = b x + d y + f.
    pub transform: [f64; 6],
    /// Height above the ground, for the shadow. 0 on the ground.
    pub lift: f64,
    pub back: FaceLayer,
    pub body: FaceLayer,
    pub eyes: FaceLayer,
    pub front: FaceLayer,
    pub near: FaceLayer,
}

impl FaceFrame {
    pub(crate) fn new() -> Self {
        Self {
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            lift: 0.0,
            back: FaceLayer::new(FaceLayerRole::Back),
            body: FaceLayer::new(FaceLayerRole::Body),
            eyes: FaceLayer::new(FaceLayerRole::Eyes),
            front: FaceLayer::new(FaceLayerRole::Front),
            near: FaceLayer::new(FaceLayerRole::Near),
        }
    }

    pub(crate) fn clear(&mut self) {
        for layer in [
            &mut self.back,
            &mut self.body,
            &mut self.eyes,
            &mut self.front,
            &mut self.near,
        ] {
            layer.clear();
        }
    }

    /// The layers in the order they are drawn. An unused one has no points.
    pub fn layers(&self) -> [&FaceLayer; 5] {
        [&self.back, &self.body, &self.eyes, &self.front, &self.near]
    }

    /// The same layers in two byte lists, the form that crosses the FFI in one copy each.
    pub fn pack(&self) -> PackedFrame {
        let layers = self.layers();
        let floats = layers.iter().map(|layer| layer.points.len()).sum::<usize>();
        let contours = layers.iter().map(|layer| layer.ends.len()).sum::<usize>();
        let mut points = Vec::with_capacity(floats * size_of::<f32>());
        let mut ends = Vec::with_capacity(contours * size_of::<u16>());
        let layers = layers.map(|layer| {
            let before = (points.len() / size_of::<[f32; 2]>()) as u16;
            let first_contour = (ends.len() / size_of::<u16>()) as u32;
            for number in &layer.points {
                points.extend_from_slice(&number.to_le_bytes());
            }
            for end in &layer.ends {
                ends.extend_from_slice(&(before + end).to_le_bytes());
            }
            PackedLayer {
                role: layer.role,
                opacity: layer.opacity,
                first_contour,
                contours: layer.ends.len() as u32,
            }
        });
        PackedFrame {
            layers,
            points,
            ends,
        }
    }
}

/// All outlines of a picture in two lists, least significant byte first.
#[derive(Debug, Clone, PartialEq)]
pub struct PackedFrame {
    /// The layers in the order they are drawn.
    pub layers: [PackedLayer; 5],
    /// x, y, x, y, ... of every contour of every layer, as 32-bit floats.
    pub points: Vec<u8>,
    /// For each contour, the index of the point after its last one, as 16-bit whole numbers. Contour i starts where
    /// contour i - 1 ends.
    pub ends: Vec<u8>,
}

/// Which contours belong to a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PackedLayer {
    pub role: FaceLayerRole,
    pub opacity: f64,
    pub first_contour: u32,
    pub contours: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contours_run_one_way() {
        let mut layer = FaceLayer::new(FaceLayerRole::Front);
        for (x, y) in [(0.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
            layer.add(x, y);
        }
        layer.close();
        assert_eq!(layer.points, [1.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
        for (x, y) in [(5.0, 5.0), (6.0, 5.0), (6.0, 6.0)] {
            layer.add(x, y);
        }
        layer.close();
        assert_eq!(layer.points[6..], [5.0, 5.0, 6.0, 5.0, 6.0, 6.0]);
        assert_eq!(layer.ends, [3, 6]);

        layer.add(9.0, 9.0);
        layer.close_above(0.1);
        assert_eq!(layer.points.len(), 12);

        let mut near = FaceLayer::new(FaceLayerRole::Near);
        near.copy_last(&layer, 1);
        assert_eq!(near.points, layer.points[6..]);
        assert_eq!(near.ends, [3]);
        near.copy_last(&layer, 2);
        assert_eq!(near.ends, [3, 6, 9]);
    }
}
