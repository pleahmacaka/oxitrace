// ported from: autoroute/drill/DrillPageArray.java

use oxitrace_geometry::{IntBox, PolylineShapeOps, TileShape};

use super::drill_page::{DrillPage, DrillPageId};

#[derive(Clone, Debug)]
pub struct DrillPageArray {
    bounds: IntBox,
    column_count: usize,
    row_count: usize,
    page_width: i32,
    page_height: i32,
    pages: Vec<Vec<DrillPage>>,
}

impl DrillPageArray {
    pub fn new(bounds: IntBox, layer_count: i32, max_page_width: i32) -> DrillPageArray {
        let length = f64::from(bounds.ur.x - bounds.ll.x);
        let height = f64::from(bounds.ur.y - bounds.ll.y);
        let column_count = (length / f64::from(max_page_width)).ceil() as i32;
        let row_count = (height / f64::from(max_page_width)).ceil() as i32;
        let page_width = (length / f64::from(column_count)).ceil() as i32;
        let page_height = (height / f64::from(row_count)).ceil() as i32;
        let column_count = column_count.max(0) as usize;
        let row_count = row_count.max(0) as usize;
        let mut pages = Vec::with_capacity(row_count);

        for j in 0..row_count {
            let mut row = Vec::with_capacity(column_count);

            for i in 0..column_count {
                let ll_x = bounds.ll.x + i as i32 * page_width;
                let ur_x = if i == column_count - 1 {
                    bounds.ur.x
                } else {
                    ll_x + page_width
                };
                let ll_y = bounds.ll.y + j as i32 * page_height;
                let ur_y = if j == row_count - 1 {
                    bounds.ur.y
                } else {
                    ll_y + page_height
                };
                row.push(DrillPage::new(
                    IntBox::new(ll_x, ll_y, ur_x, ur_y),
                    layer_count,
                ));
            }

            pages.push(row);
        }

        DrillPageArray {
            bounds,
            column_count,
            row_count,
            page_width,
            page_height,
            pages,
        }
    }

    pub fn page(&self, id: DrillPageId) -> &DrillPage {
        &self.pages[id.row][id.column]
    }

    pub fn page_mut(&mut self, id: DrillPageId) -> &mut DrillPage {
        &mut self.pages[id.row][id.column]
    }

    pub fn column_count(&self) -> usize {
        self.column_count
    }

    pub fn row_count(&self) -> usize {
        self.row_count
    }

    pub fn overlapping_pages(&self, shape: &TileShape) -> Vec<DrillPageId> {
        let mut result = Vec::new();
        let shape_box = shape.bounding_box().intersection(&self.bounds);
        let min_j = (f64::from(shape_box.ll.y - self.bounds.ll.y) / f64::from(self.page_height))
            .floor() as i32;
        let max_j = f64::from(shape_box.ur.y - self.bounds.ll.y) / f64::from(self.page_height);
        let min_i = (f64::from(shape_box.ll.x - self.bounds.ll.x) / f64::from(self.page_width))
            .floor() as i32;
        let max_i = f64::from(shape_box.ur.x - self.bounds.ll.x) / f64::from(self.page_width);
        let mut j = min_j;

        while f64::from(j) < max_j {
            let mut i = min_i;

            while f64::from(i) < max_i {
                let id = DrillPageId {
                    row: j as usize,
                    column: i as usize,
                };
                let page_shape = TileShape::Box(self.page(id).shape);

                if shape.intersection(&page_shape).dimension() > 1 {
                    result.push(id);
                }

                i += 1;
            }

            j += 1;
        }

        result
    }

    pub fn page_ids(&self) -> impl Iterator<Item = DrillPageId> + '_ {
        (0..self.row_count).flat_map(move |row| {
            (0..self.column_count).map(move |column| DrillPageId { row, column })
        })
    }
}
