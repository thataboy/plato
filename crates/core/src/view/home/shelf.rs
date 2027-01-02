use std::thread;
use std::sync::Mutex;
use std::path::PathBuf;
use lazy_static::lazy_static;
use super::book::Book;
use crate::device::CURRENT_DEVICE;
use crate::view::{View, Event, Hub, Bus, Id, ID_FEEDER, RenderQueue, RenderData};
use crate::view::BIG_BAR_HEIGHT;
use crate::view::filler::Filler;
use crate::document::open;
use crate::framebuffer::{Framebuffer, UpdateMode};
use crate::settings::{FirstColumn, LibraryView};
use crate::geom::{Rectangle, Dir, CycleDir};
use crate::color::WHITE;
use crate::gesture::GestureEvent;
use crate::unit::scale_by_dpi;
use crate::metadata::Info;
use crate::geom::divide;
use crate::font::Fonts;
use crate::context::Context;

lazy_static! {
    static ref EXCLUSIVE_ACCESS: Mutex<u8> = Mutex::new(0);
}

struct CoverGrid {
    columns: i32,
    rows: i32,
}

impl CoverGrid {
    fn new(rect: Rectangle, dpi: u16) -> Self {
        // Preferred tile dimensions at 300 DPI, including the caption. The
        // Libra's 421 × 728 tiles have a little room to spare on both axes.
        let closest_fit = |span: i32, preferred: f32| {
            let target = scale_by_dpi(preferred, dpi);
            let span = span as f32;
            if span <= target {
                return 1;
            }
            let count = (span / target) as i32;
            let larger = span / count as f32;
            let smaller = span / (count + 1) as f32;
            if (smaller - target).abs() <= (larger - target).abs() {
                count + 1
            } else {
                count
            }
        };
        Self {
            columns: closest_fit(rect.max.x - rect.min.x, 400.0),
            rows: closest_fit(rect.max.y - rect.min.y, 630.0),
        }
    }

    fn capacity(&self) -> usize {
        (self.rows * self.columns) as usize
    }

    fn cell(&self, shelf: Rectangle, index: usize) -> Rectangle {
        let column = index as i32 % self.columns;
        let row = index as i32 / self.columns;
        let x = |i| shelf.min.x + shelf.width() as i32 * i / self.columns;
        let y = |i| shelf.min.y + shelf.height() as i32 * i / self.rows;
        rect![x(column), y(row), x(column + 1), y(row + 1)]
    }
}

pub struct Shelf {
    id: Id,
    pub rect: Rectangle,
    children: Vec<Box<dyn View>>,
    first_column: FirstColumn,
    library_view: LibraryView,
}

impl Shelf {
    pub fn new(rect: Rectangle, first_column: FirstColumn, library_view: LibraryView) -> Shelf {
        Shelf {
            id: ID_FEEDER.next(),
            rect,
            children: Vec::new(),
            first_column,
            library_view,
        }
    }

    pub fn set_first_column(&mut self, first_column: FirstColumn) {
        self.first_column = first_column;
    }

    pub fn set_library_view(&mut self, library_view: LibraryView) {
        self.library_view = library_view;
    }

    pub fn max_items(&self) -> usize {
        if self.library_view == LibraryView::Cover {
            CoverGrid::new(self.rect, CURRENT_DEVICE.dpi).capacity()
        } else {
            let row_height = scale_by_dpi(BIG_BAR_HEIGHT, CURRENT_DEVICE.dpi) as i32;
            ((self.rect.max.y - self.rect.min.y) / row_height).max(1) as usize
        }
    }

    pub fn preview_path(&mut self, path: &PathBuf, hub: &Hub, context: &Context) -> Option<PathBuf> {
        if self.library_view != LibraryView::TextOnly {
            // The on-disk preview is shared by all shelf sizes and orientations.
            let dpi = CURRENT_DEVICE.dpi;
            let big_height = scale_by_dpi(BIG_BAR_HEIGHT, dpi) as i32;
            let th = 3 * big_height;
            let tw = 3 * th / 4;
            let thumb_path = context.library.thumbnail_preview(path);
            if !thumb_path.exists() {
                let hub2 = hub.clone();
                let thumb_path2 = thumb_path.to_string_lossy().into_owned();
                let full_path = context.library.home.join(path);
                let path = path.clone();
                thread::spawn(move || {
                    // This is a hack to circumvent a segfault (EXC_BAD_ACCESS)
                    // triggered by loading multiple jp2 pixmaps in parallel.
                    let _guard = EXCLUSIVE_ACCESS.lock().unwrap();
                    open(full_path).and_then(|mut doc| {
                        doc.preview_pixmap(tw as f32, th as f32, CURRENT_DEVICE.color_samples())
                    }).map(|pixmap| {
                        if pixmap.save(&thumb_path2).is_ok() {
                            hub2.send(Event::RefreshBookPreview(path, Some(PathBuf::from(thumb_path2)))).ok();
                        }
                    })
                });
                Some(PathBuf::default())
            } else {
                Some(thumb_path)
            }
        } else {
            None
        }
    }

    pub fn update(&mut self, metadata: &[Info], hub: &Hub, rq: &mut RenderQueue, context: &Context) {
        self.children.clear();
        if self.rect.is_empty() {
            return;
        }
        let max_items = self.max_items();
        // clear screen if not all slots are filled
        if metadata.len() < max_items {
            let filler = Filler::new(rect![self.rect.min.x,
                                           self.rect.min.y,
                                           self.rect.max.x,
                                           self.rect.max.y],
                                     WHITE);
            self.children.push(Box::new(filler) as Box<dyn View>);
        }

        if self.library_view == LibraryView::Cover {
            let grid = CoverGrid::new(self.rect, CURRENT_DEVICE.dpi);
            for (index, info) in metadata.iter().enumerate() {
                let preview_path = self.preview_path(&info.file.path, hub, context);
                let book = Book::new(grid.cell(self.rect, index),
                                     info.clone(),
                                     index,
                                     self.first_column,
                                     true,
                                     preview_path,
                                     context.settings.cover_image_gamma,
                                     context.settings.cover_image_cache_size);
                self.children.push(Box::new(book) as Box<dyn View>);
            }
        } else {
            // List view
            let book_heights = divide(self.rect.height() as i32, max_items as i32);
            let mut y_pos = self.rect.min.y;

            for (index, info) in metadata.iter().enumerate() {
                let y_min = y_pos;
                let y_max = y_pos + book_heights[index];

                let preview_path = self.preview_path(&info.file.path, hub, context);
                let book = Book::new(rect![self.rect.min.x, y_min,
                                           self.rect.max.x, y_max],
                                     info.clone(),
                                     index,
                                     self.first_column,
                                     false,
                                     preview_path,
                                     1.0,
                                     context.settings.cover_image_cache_size);
                self.children.push(Box::new(book) as Box<dyn View>);

                y_pos += book_heights[index];
            }
        }

        rq.add(RenderData::new(self.id, self.rect, UpdateMode::Partial));
    }
}

impl View for Shelf {
    fn handle_event(&mut self, evt: &Event, _hub: &Hub, bus: &mut Bus, _rq: &mut RenderQueue, _context: &mut Context) -> bool {
        match *evt {
            Event::Gesture(GestureEvent::Swipe { dir, start, .. }) if self.rect.includes(start) => {
                match dir {
                    Dir::West => {
                        bus.push_back(Event::Page(CycleDir::Next));
                        true
                    },
                    Dir::East => {
                        bus.push_back(Event::Page(CycleDir::Previous));
                        true
                    },
                    _ => false,
                }
            },
            _ => false,
        }
    }

    fn render(&self, _fb: &mut dyn Framebuffer, _rect: Rectangle, _fonts: &mut Fonts) {
    }

    fn rect(&self) -> &Rectangle {
        &self.rect
    }

    fn rect_mut(&mut self) -> &mut Rectangle {
        &mut self.rect
    }

    fn children(&self) -> &Vec<Box<dyn View>> {
        &self.children
    }

    fn children_mut(&mut self) -> &mut Vec<Box<dyn View>> {
        &mut self.children
    }

    fn id(&self) -> Id {
        self.id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{SMALL_BAR_HEIGHT, THICKNESS_MEDIUM};

    #[test]
    fn cover_grid_fits_portrait_and_landscape_shelves() {
        // Screen width, height, DPI, then (columns, rows) in each orientation.
        let screens = [
            (900, 1200, 300, (2, 2), (3, 1)),  // 5"
            (1072, 1448, 300, (3, 2), (4, 2)), // 6" Voyage
            (1264, 1680, 300, (3, 2), (4, 2)), // 7" Libra
            (1440, 1920, 300, (4, 3), (5, 2)), // 8"
            (1800, 2400, 300, (5, 4), (6, 3)), // 10"
            (636, 848, 212, (2, 2), (3, 1)),   // 5"
            (758, 1024, 212, (3, 2), (4, 2)),  // 6"
        ];
        for (w, h, dpi, portrait, landscape) in screens {
            let bar = scale_by_dpi(SMALL_BAR_HEIGHT, dpi) as i32;
            let (small, big) = crate::geom::halves(scale_by_dpi(THICKNESS_MEDIUM, dpi) as i32);
            for (width, height, expected) in [(w, h, portrait), (h, w, landscape)] {
                let shelf = rect![0, bar + big, width, height - bar - small];
                let grid = CoverGrid::new(shelf, dpi);
                assert_eq!((grid.columns, grid.rows), expected, "{width}×{height} at {dpi} DPI");
                let cells: Vec<_> = (0..grid.capacity()).map(|i| grid.cell(shelf, i)).collect();
                assert_eq!(cells[0].min, shelf.min);
                assert_eq!(cells.last().unwrap().max, shelf.max);
                assert_eq!(cells.iter().map(Rectangle::area).sum::<u32>(), shelf.area());
            }
        }
    }

    #[test]
    fn cover_grid_uses_the_remaining_shelf_when_bars_are_open() {
        let shelf = rect![0, 335, 1440, 1697];
        let grid = CoverGrid::new(shelf, 300);
        assert_eq!((grid.columns, grid.rows), (4, 2));
        let shelf = rect![10, 530, 310, 690];
        let grid = CoverGrid::new(shelf, 300);
        assert_eq!(grid.capacity(), 1);
        assert_eq!(grid.cell(shelf, 0), shelf);
    }
}
