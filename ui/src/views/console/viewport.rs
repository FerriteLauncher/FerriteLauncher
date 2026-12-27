//! Where a console is scrolled to.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use gpui_component::scroll::ScrollbarHandle;

/// The height of a row.
pub const ROW: Pixels = px(18.);

/// The scrollbar works with `f32` pixels, which are too coarse for the
/// height of millions of rows; a log higher than this is told to it
/// shrunk to this height.
const HIGHEST: f64 = 4_000_000.;

/// The part of a log that shows. Rows are counted from the first one of
/// the log, so that nothing moves when rows are added at the end or
/// dropped at the start.
#[derive(Debug, Default)]
pub struct Viewport {
    pub bounds: Bounds<Pixels>,
    /// The rows there are.
    rows: Range<u64>,
    /// The row at the upper edge, with the part of it that is hidden.
    top: f64,
    /// Whether it is left behind the newest row.
    behind: bool,
    /// The end of the rows when it was left behind.
    left_at: u64,
    /// How far it is scrolled to the right.
    aside: Pixels,
    /// The width of the widest row that has shown. The width of the others
    /// is not known, and they are not needed to read what shows.
    widest: Pixels,
}

impl Viewport {
    /// How many rows fit.
    fn fit(&self) -> f64 {
        f64::from(self.bounds.size.height / ROW)
    }

    fn lowest(&self) -> f64 {
        (self.rows.end as f64 - self.fit()).max(self.rows.start as f64)
    }

    /// Take in the size of the console and the rows there are now: go to
    /// the newest row, unless the person has scrolled away from it.
    pub fn settle(&mut self, bounds: Bounds<Pixels>, rows: Range<u64>) {
        self.bounds = bounds;
        self.rows = rows;
        if self.behind {
            self.top = self.top.clamp(self.rows.start as f64, self.lowest());
        } else {
            self.top = self.lowest();
            self.left_at = self.rows.end;
        }
        self.scroll_aside_to(self.aside);
    }

    /// Take in the width of a row that shows, with the space around it.
    pub fn show_row(&mut self, width: Pixels) {
        self.widest = self.widest.max(width);
    }

    /// How far the rows are moved to the left.
    pub fn aside(&self) -> Pixels {
        self.aside
    }

    pub fn scroll_aside_to(&mut self, aside: Pixels) {
        let most = (self.widest - self.bounds.size.width).max(px(0.));
        self.aside = aside.clamp(px(0.), most);
    }

    /// Scroll to the right by `by`; whether that moved anything.
    pub fn scroll_aside(&mut self, by: Pixels) -> bool {
        let before = self.aside;
        self.scroll_aside_to(before + by);
        self.aside != before
    }

    /// The rows that show, and where the first of them is above the upper
    /// edge.
    pub fn visible(&self) -> (Range<u64>, Pixels) {
        let first = self.top.floor();
        let last = (self.top + self.fit()).ceil() as u64;
        let above = ROW * (self.top - first) as f32;
        (first as u64..last.min(self.rows.end), above)
    }

    /// The person scrolls so that `top` is at the upper edge. At the
    /// newest row the console follows again.
    pub fn scroll_to(&mut self, top: f64) {
        self.top = top.clamp(self.rows.start as f64, self.lowest());
        self.behind = self.top < self.lowest() - 0.01;
    }

    /// Scroll by `rows`; whether that moved anything.
    pub fn scroll_by(&mut self, rows: f64) -> bool {
        let before = self.top;
        self.scroll_to(before + rows);
        self.top != before
    }

    /// Bring a row into view that the person looks for, and stay there even
    /// if it is the newest one.
    pub fn show(&mut self, row: u64) {
        let row = row as f64;
        if row < self.top || row + 1. > self.top + self.fit() {
            self.scroll_to((row - self.fit() / 2.).floor());
        }
        self.behind = true;
    }

    /// Follow the newest row no longer.
    pub fn stay(&mut self) {
        self.behind = true;
    }

    /// Bring this part of a row into view, sideways.
    pub fn show_aside(&mut self, part: Range<Pixels>, margin: Pixels) {
        let width = self.bounds.size.width;
        let shown = self.aside + margin..self.aside + width - margin;
        if part.start < shown.start || part.end > shown.end {
            // From the start of the line if that is enough.
            let start = part.end > width - margin;
            self.scroll_aside_to(if start {
                part.start - width / 3.
            } else {
                px(0.)
            });
        }
    }

    /// The rows of a page, for the page keys.
    pub fn page(&self) -> f64 {
        (self.fit().floor() - 1.).max(1.)
    }

    pub fn go_to_first(&mut self) {
        self.scroll_to(self.rows.start as f64);
    }

    pub fn go_to_newest(&mut self) {
        self.scroll_to(self.lowest());
    }

    /// How many rows came since the person scrolled away from the newest
    /// one; `None` while that one shows.
    pub fn behind(&self) -> Option<u64> {
        (self.top < self.lowest() - 0.01).then(|| self.rows.end.saturating_sub(self.left_at))
    }
}

/// A [`Viewport`] that the scrollbar moves too.
#[derive(Clone, Default)]
pub struct Scroll(pub Rc<RefCell<Viewport>>);

impl Scroll {
    /// The height told to the scrollbar, and the part of it that is off
    /// the screen.
    fn heights(view: &Viewport) -> (f64, f64) {
        let rows = view.rows.end.saturating_sub(view.rows.start) as f64;
        let height = (rows * f64::from(ROW)).min(HIGHEST);
        let hidden = height - f64::from(view.bounds.size.height);
        (height, hidden.max(0.))
    }
}

impl ScrollbarHandle for Scroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().bounds
    }

    fn offset(&self) -> Point<Pixels> {
        let view = self.0.borrow();
        let start = view.rows.start as f64;
        let range = view.lowest() - start;
        if range <= 0. {
            return point(-view.aside, px(0.));
        }
        let (_, hidden) = Self::heights(&view);
        let y = (view.top - start) / range * hidden;
        point(-view.aside, px(-y as f32))
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        // The bar that goes sideways gives the height back as it was.
        let sideways = offset.y == self.offset().y;
        let mut view = self.0.borrow_mut();
        view.scroll_aside_to(-offset.x);
        let (_, hidden) = Self::heights(&view);
        let down = -f64::from(offset.y);
        if sideways || hidden <= 0. {
        } else if down > hidden - 0.5 {
            view.go_to_newest();
        } else {
            let start = view.rows.start as f64;
            let top = start + down / hidden * (view.lowest() - start);
            view.scroll_to(top);
        }
    }

    fn content_size(&self) -> Size<Pixels> {
        let view = self.0.borrow();
        let (height, _) = Self::heights(&view);
        size(view.bounds.size.width.max(view.widest), px(height as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A console with room for ten rows.
    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(500.), ROW * 10.))
    }

    fn shown(v: &Viewport) -> Range<u64> {
        v.visible().0
    }

    #[test]
    fn follows_until_the_person_scrolls_away() {
        let mut v = Viewport::default();
        v.settle(bounds(), 0..5);
        assert_eq!(shown(&v), 0..5);
        v.settle(bounds(), 0..50);
        assert_eq!(shown(&v), 40..50);
        assert_eq!(v.behind(), None);

        assert!(v.scroll_by(-20.));
        v.settle(bounds(), 0..80);
        assert_eq!(shown(&v), 20..30);
        assert_eq!(v.behind(), Some(30));
        // Old rows that are dropped move nothing either, until they are
        // the ones that show.
        v.settle(bounds(), 15..90);
        assert_eq!(shown(&v), 20..30);
        v.settle(bounds(), 25..99);
        assert_eq!(shown(&v), 25..35);

        // Down to the newest row again.
        assert!(v.scroll_by(1000.));
        assert!(!v.scroll_by(1.));
        assert_eq!(v.behind(), None);
        v.settle(bounds(), 25..200);
        assert_eq!(shown(&v), 190..200);
        v.go_to_first();
        assert_eq!(shown(&v), 25..35);
        v.go_to_newest();
        assert_eq!(v.behind(), None);
    }

    #[test]
    fn a_smaller_console_still_follows() {
        let mut v = Viewport::default();
        v.settle(bounds(), 0..50);
        let mut small = bounds();
        small.size.height = ROW * 4.5;
        v.settle(small, 0..50);
        assert_eq!(v.visible(), (45..50, ROW * 0.5));
        assert_eq!(v.behind(), None);
    }

    #[test]
    fn shows_what_is_looked_for() {
        let mut v = Viewport::default();
        v.settle(bounds(), 0..100);
        // Already in view, and it stays there.
        v.show(95);
        assert_eq!((shown(&v), v.behind()), (90..100, None));
        v.settle(bounds(), 0..200);
        assert_eq!((shown(&v), v.behind()), (90..100, Some(100)));
        // Far away: with the rows around it.
        for (row, rows) in [(150, 145..155), (199, 190..200), (1, 0..10)] {
            v.show(row);
            assert_eq!(shown(&v), rows);
            assert_eq!(v.behind().is_none(), row == 199);
        }

        v.show_row(px(2000.));
        v.show_aside(px(100.)..px(150.), px(12.));
        assert_eq!(v.aside(), px(0.));
        v.show_aside(px(1000.)..px(1050.), px(12.));
        assert!(v.aside() > px(600.) && v.aside() < px(988.));
        let there = v.aside();
        v.show_aside(px(1100.)..px(1150.), px(12.));
        assert_eq!(v.aside(), there);
        v.show_aside(px(20.)..px(60.), px(12.));
        assert_eq!(v.aside(), px(0.));
    }

    #[test]
    fn long_rows_are_read_to_their_end() {
        let scroll = Scroll::default();
        let mut v = scroll.0.borrow_mut();
        v.settle(bounds(), 0..50);
        assert!(!v.scroll_aside(px(10.)));
        v.show_row(px(800.));
        v.show_row(px(100.));
        assert!(v.scroll_aside(px(1000.)));
        assert_eq!(v.aside(), px(300.));
        // New lines and other rows do not change that.
        v.settle(bounds(), 0..100);
        assert_eq!(v.aside(), px(300.));
        assert_eq!(v.behind(), None);
        let mut wide = bounds();
        wide.size.width = px(700.);
        v.settle(wide, 0..100);
        assert_eq!(v.aside(), px(100.));
        drop(v);

        assert_eq!(scroll.content_size().width, px(800.));
        assert_eq!(scroll.offset().x, px(-100.));
        let down = scroll.offset().y;
        scroll.set_offset(point(px(-40.), down));
        assert_eq!(scroll.0.borrow().aside(), px(40.));
        assert_eq!(scroll.0.borrow().behind(), None);
    }

    #[test]
    fn the_scrollbar_reaches_every_part_of_a_huge_log() {
        let scroll = Scroll::default();
        for rows in [50, 1_000_000_000_000] {
            scroll.0.borrow_mut().settle(bounds(), 0..rows);
            let height = scroll.content_size().height;
            let lowest = -(height - bounds().size.height);
            assert!((scroll.offset().y - lowest).abs() < px(1.));
            scroll.set_offset(point(px(0.), px(0.)));
            assert_eq!(shown(&scroll.0.borrow()), 0..10);
            scroll.set_offset(point(px(0.), lowest / 2.));
            let middle = shown(&scroll.0.borrow()).start as f64 / rows as f64;
            assert!((0.4..0.6).contains(&middle), "{middle}");
            scroll.set_offset(point(px(0.), lowest));
            assert_eq!(scroll.0.borrow().behind(), None);
        }
    }
}
