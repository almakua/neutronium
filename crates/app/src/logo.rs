use gpui::{Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, canvas, point, px};
use theme::Theme;

// the atom mark in a 24 by 24 box: faint ring, tilted orbit, nucleus and one electron
pub fn logo(size: f32, theme: &Theme) -> impl IntoElement + use<> {
    let ring = theme::with_alpha(theme.focus, 0.5);
    let orbit = theme::with_alpha(theme.tile_accents.code, 0.7);
    let nucleus = theme.focus;
    let electron = theme.tile_accents.code;
    let scale = size / 24.;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| -> Point<Pixels> {
                point(
                    bounds.origin.x + px(x * scale),
                    bounds.origin.y + px(y * scale),
                )
            };
            let mut paint = |builder: PathBuilder, color: Hsla| {
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            };
            // the outer ring
            let mut builder = PathBuilder::stroke(px(1.5 * scale));
            ellipse(&mut builder, point(px(0.), px(0.)), 9. * scale, 9. * scale);
            builder.translate(at(12., 12.));
            paint(builder, ring);
            // the tilted orbit
            let mut builder = PathBuilder::stroke(px(1.2 * scale));
            ellipse(&mut builder, point(px(0.), px(0.)), 9. * scale, 3.6 * scale);
            builder.rotate(-30.);
            builder.translate(at(12., 12.));
            paint(builder, orbit);
            // nucleus and electron
            let mut builder = PathBuilder::fill();
            ellipse(
                &mut builder,
                point(px(0.), px(0.)),
                3.6 * scale,
                3.6 * scale,
            );
            builder.translate(at(12., 12.));
            paint(builder, nucleus);
            let mut builder = PathBuilder::fill();
            ellipse(
                &mut builder,
                point(px(0.), px(0.)),
                1.8 * scale,
                1.8 * scale,
            );
            builder.translate(at(19.5, 7.6));
            paint(builder, electron);
        },
    )
    .size(px(size))
}

// a closed ellipse made of two half arcs
fn ellipse(builder: &mut PathBuilder, center: Point<Pixels>, rx: f32, ry: f32) {
    let radii = point(px(rx), px(ry));
    let left = point(center.x - px(rx), center.y);
    let right = point(center.x + px(rx), center.y);
    builder.move_to(right);
    builder.arc_to(radii, px(0.), false, true, left);
    builder.arc_to(radii, px(0.), false, true, right);
    builder.close();
}
