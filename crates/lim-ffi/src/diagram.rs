//! Mermaid diagrams as pictures: Android draws no SVG of its own.

use std::panic::catch_unwind;
use std::sync::{Arc, LazyLock};

use merman::svg::SvgPipeline;
use merman::{
    MermaidEngine, OperationControl, RenderOutput, RenderRequest, Renderer,
    SourcePresentationConfig, SvgRequest,
};
use resvg::{tiny_skia, usvg};

/// The longest side of a picture, in pixels.
const MOST: f32 = 4096.;

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct Diagram {
    pub png: Vec<u8>,
    /// The size it wants to be shown at, in dp.
    pub width: u32,
    pub height: u32,
}

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    // Where Android keeps them, which the above may not look in.
    fonts.load_fonts_dir("/system/fonts");
    let family = ["Roboto", "Arial", "DejaVu Sans"].into_iter().find(|name| {
        let mut faces = fonts.faces();
        faces.any(|f| f.families.iter().any(|(family, _)| family == name))
    });
    if let Some(family) = family {
        // Diagrams ask for fonts a phone lacks, ending in one of these.
        fonts.set_sans_serif_family(family);
        fonts.set_serif_family(family);
    }
    Arc::new(fonts)
});

/// None for what cannot be drawn, such as one still being written; its code is
/// shown instead. Slow: call it off the main thread. `scale` is pixels per dp.
#[uniffi::export]
pub fn render_mermaid(source: String, dark: bool, scale: f32) -> Option<Diagram> {
    // Agents write this text, so a panic in the renderer must not end the app.
    catch_unwind(|| picture(&svg(&source, dark)?, scale)).ok()?
}

fn picture(svg: &str, scale: f32) -> Option<Diagram> {
    let mut options = usvg::Options {
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    let sans = usvg::fontdb::Family::SansSerif;
    options.font_family = FONTS.family_name(&sans).into();
    let tree = usvg::Tree::from_str(svg, &options).ok()?;
    let size = tree.size();
    let scale = scale.min(MOST / size.width().max(size.height()));
    let pixels = |side: f32| (side * scale).ceil().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(pixels(size.width()), pixels(size.height()))?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(Diagram {
        png: pixmap.encode_png().ok()?,
        width: size.width().ceil() as u32,
        height: size.height().ceil() as u32,
    })
}

/// As the desktop draws it (`lim-desktop/src/mermaid.rs`).
fn svg(source: &str, dark: bool) -> Option<String> {
    let config = SourcePresentationConfig::from_value(if dark {
        // The dark theme's own pie slices are all but black, lost on the page.
        serde_json::json!({
            "theme": "dark",
            "themeVariables": {
                "pie1": "#3b5bdb", "pie2": "#a61e4d", "pie3": "#2b8a3e",
                "pie4": "#e8590c", "pie5": "#6741d9", "pie6": "#0b7285",
                "pieStrokeColor": "#adb5bd", "pieOuterStrokeColor": "#adb5bd",
            },
        })
    } else {
        serde_json::json!({ "theme": "default" })
    });
    let renderer =
        Renderer::new().with_presentation_engine(MermaidEngine::new().with_site_config(config));
    // Without HTML labels, which resvg cannot draw.
    let request = SvgRequest::default().with_pipeline(SvgPipeline::resvg_safe());
    let request = RenderRequest::svg(source, OperationControl::new(), request);
    match renderer.render(request).ok()? {
        RenderOutput::Svg(Some(svg)) => Some(svg.svg().to_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_a_diagram_at_the_scale_asked() {
        let drawn = render_mermaid("flowchart LR\nAlpha --> Beta".into(), false, 2.).unwrap();
        let picture = tiny_skia::Pixmap::decode_png(&drawn.png).unwrap();
        assert!(
            picture.width() >= drawn.width * 2 - 2,
            "{}",
            picture.width()
        );
        assert!(drawn.width > 100 && drawn.height > 20);
        let wide = render_mermaid("flowchart LR\nA-->B".into(), true, 1000.).unwrap();
        let picture = tiny_skia::Pixmap::decode_png(&wide.png).unwrap();
        assert!(picture.width().max(picture.height()) <= MOST as u32 + 1);
    }

    #[test]
    fn labels_are_drawn_with_a_font_that_is_here() {
        let ink = |source: &str| {
            let drawn = render_mermaid(source.into(), false, 1.).unwrap();
            let picture = tiny_skia::Pixmap::decode_png(&drawn.png).unwrap();
            picture
                .pixels()
                .iter()
                .filter(|p| p.red() < 100 && p.alpha() > 200)
                .count()
        };
        assert!(ink("flowchart LR\n  a[WWWWWWWW]") > ink("flowchart LR\n  a[\" \"]") + 50);
    }

    #[test]
    fn leaves_what_is_not_a_diagram() {
        assert_eq!(render_mermaid("not a diagram".into(), false, 1.), None);
    }
}
