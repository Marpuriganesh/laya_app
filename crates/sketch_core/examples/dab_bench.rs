use sketch_core::brush::BrushTipRasterizer;
use std::time::Instant;
fn main() {
    let rasterizer = BrushTipRasterizer::new();
    let mut mask = Vec::new();
    for (radius, dabs) in [(4.0_f32, 20000), (20.0, 4000), (100.0, 200)] {
        let start = Instant::now();
        for _ in 0..dabs {
            let c = radius + 1.0;
            rasterizer.render_auto_brush(radius, 1.0, 0.0, 0.5, c, c, true, Default::default(), &mut mask);
            std::hint::black_box(&mask);
        }
        println!("radius {radius}: {:?}", start.elapsed());
    }
}
