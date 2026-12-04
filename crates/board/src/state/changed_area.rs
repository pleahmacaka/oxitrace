// ported from: board/state/ChangedArea.java

use oxitrace_geometry::{FloatPoint, IntBox, IntOctagon, PolylineShapeOps, TileShape};

#[derive(Clone, Copy, Debug)]
struct MutableOctagon {
    lx: f64,
    ly: f64,
    rx: f64,
    uy: f64,
    ulx: f64,
    lrx: f64,
    llx: f64,
    urx: f64,
}

impl MutableOctagon {
    const EMPTY: MutableOctagon = MutableOctagon {
        lx: i32::MAX as f64,
        ly: i32::MAX as f64,
        rx: i32::MIN as f64,
        uy: i32::MIN as f64,
        ulx: i32::MAX as f64,
        lrx: i32::MIN as f64,
        llx: i32::MAX as f64,
        urx: i32::MIN as f64,
    };

    fn to_int(self) -> IntOctagon {
        if self.rx < self.lx || self.uy < self.ly || self.lrx < self.ulx || self.urx < self.llx {
            return IntOctagon::EMPTY;
        }

        IntOctagon::new(
            self.lx.floor() as i32,
            self.ly.floor() as i32,
            self.rx.ceil() as i32,
            self.uy.ceil() as i32,
            self.ulx.floor() as i32,
            self.lrx.ceil() as i32,
            self.llx.floor() as i32,
            self.urx.ceil() as i32,
        )
    }
}

#[derive(Clone, Debug)]
pub struct ChangedArea {
    arr: Vec<MutableOctagon>,
}

impl ChangedArea {
    pub fn new(layer_count: i32) -> ChangedArea {
        ChangedArea {
            arr: vec![MutableOctagon::EMPTY; layer_count.max(0) as usize],
        }
    }

    pub fn join(&mut self, point: FloatPoint, layer: i32) {
        let current = &mut self.arr[layer as usize];
        current.lx = point.x.min(current.lx);
        current.ly = point.y.min(current.ly);
        current.rx = current.rx.max(point.x);
        current.uy = current.uy.max(point.y);

        let diff = point.x - point.y;
        current.ulx = current.ulx.min(diff);
        current.lrx = current.lrx.max(diff);

        let sum = point.x + point.y;
        current.llx = current.llx.min(sum);
        current.urx = current.urx.max(sum);
    }

    pub fn join_shape(&mut self, shape: &TileShape, layer: i32) {
        for i in 0..shape.border_line_count() {
            self.join(shape.corner_approx(i), layer);
        }
    }

    pub fn area(&self, layer: i32) -> IntOctagon {
        self.arr[layer as usize].to_int()
    }

    pub fn surrounding_box(&self) -> IntBox {
        let mut llx = i32::MAX;
        let mut lly = i32::MAX;
        let mut urx = i32::MIN;
        let mut ury = i32::MIN;

        for current in &self.arr {
            llx = llx.min(current.lx.floor() as i32);
            lly = lly.min(current.ly.floor() as i32);
            urx = urx.max(current.rx.ceil() as i32);
            ury = ury.max(current.uy.ceil() as i32);
        }

        if llx > urx || lly > ury {
            return IntBox::EMPTY;
        }

        IntBox::new(llx, lly, urx, ury)
    }

    pub fn set_empty(&mut self, layer: i32) {
        self.arr[layer as usize] = MutableOctagon::EMPTY;
    }
}
