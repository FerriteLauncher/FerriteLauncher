//! Many rows of one height on a page that scrolls. Only those in view are
//! built and drawn, so a list with hundreds of rows costs no more than what
//! shows of it.
//!
//! [`gpui::uniform_list`] does the same for a list that scrolls by itself.
//! These rows are a part of a page, and the page scrolls.

use std::ops::Range;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

type Build = Box<dyn FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

pub struct Rows {
    count: usize,
    height: Pixels,
    build: Option<Build>,
}

/// `count` rows, each `height` high. `build` makes those of a range.
pub fn rows<R: IntoElement>(
    count: usize,
    height: Pixels,
    build: impl FnOnce(Range<usize>, &mut Window, &mut App) -> Vec<R> + 'static,
) -> Rows {
    Rows {
        count,
        height,
        build: Some(Box::new(move |range, window, cx| {
            let rows = build(range, window, cx);
            rows.into_iter().map(|r| r.into_any_element()).collect()
        })),
    }
}

/// The rows of a list that begins at `top` which the part of the window
/// from `from` to `to` shows.
fn in_view(count: usize, height: Pixels, top: Pixels, from: Pixels, to: Pixels) -> Range<usize> {
    let place = |y: Pixels| (y - top) / height;
    let first = place(from).floor().max(0.) as usize;
    let end = place(to).ceil().max(0.) as usize;
    first.min(count)..end.min(count)
}

impl Element for Rows {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = (self.height * self.count as f32).into();
        style.flex_shrink = 0.;
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let Some(build) = self.build.take() else {
            return Vec::new();
        };
        let shown = window.content_mask().bounds;
        let top = bounds.origin.y;
        let range = in_view(self.count, self.height, top, shown.top(), shown.bottom());
        let mut rows = build(range.clone(), window, cx);
        let space = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(self.height),
        );
        for (row, i) in rows.iter_mut().zip(range) {
            let at = bounds.origin + point(px(0.), self.height * i as f32);
            row.layout_as_root(space, window, cx);
            row.prepaint_at(at, window, cx);
        }
        rows
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        rows: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for row in rows {
            row.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_in_view() {
        let shown = |top: f32| in_view(300, px(40.), px(top), px(100.), px(500.));
        assert_eq!(shown(100.), 0..10);
        assert_eq!(shown(120.), 0..10);
        assert_eq!(shown(80.), 0..11);
        assert_eq!(shown(-3900.), 100..110);
        // Below the window, above it, and at the end.
        assert_eq!(shown(600.), 0..0);
        assert_eq!(shown(-20_000.), 300..300);
        assert_eq!(shown(-11_700.), 295..300);
    }
}
