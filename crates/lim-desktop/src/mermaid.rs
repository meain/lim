//! Draws ```` ```mermaid ```` blocks in markdown as diagrams.

use std::panic::catch_unwind;
use std::sync::Arc;

use gpui_kit::component::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast::Node,
};
use gpui_kit::{App, Image, ImageFormat, IntoElement, ParentElement, Styled, Window, div, img, px};
use merman::svg::SvgPipeline;
use merman::{
    MermaidEngine, OperationControl, RenderOutput, RenderRequest, Renderer,
    SourcePresentationConfig, SvgRequest,
};

/// What markdown views are given to draw diagrams in the current theme.
pub fn extensions(dark: bool) -> MarkdownExtensions {
    MarkdownExtensions::default()
        .plugin(Mermaid { dark })
        // Views parse again only when this changes, which a new theme must do.
        .parser_revision(u64::from(dark))
}

struct Mermaid {
    dark: bool,
}

impl MarkdownPlugin for Mermaid {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "mermaid"
    }

    /// Runs off the UI thread. A diagram that cannot be drawn, such as one still
    /// being streamed, stays a code block.
    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Code(code) = node else {
            return None;
        };
        if code.lang.as_deref() != Some("mermaid") {
            return None;
        }
        // Agents write this text, so a panic in the renderer must not end the app.
        let svg = catch_unwind(|| svg(&code.value, self.dark)).ok()??;
        let (width, height) = size(&svg)?;
        let diagram = Diagram {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
            width,
            height,
        };
        Some(
            MarkdownNode::new("mermaid", diagram)
                .text(code.value.clone())
                .markdown(cx.node_source(node)?.to_owned())
                .accessibility_label("Mermaid diagram"),
        )
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, _: &mut App) -> impl IntoElement {
        // Sized here and not by the image, which loads after the first layout.
        let diagram = node.data::<Diagram>().map(|d| {
            let mut frame = div().relative().w_full().max_w(px(d.width));
            frame.style().aspect_ratio = Some(d.width / d.height);
            frame.child(img(d.image.clone()).absolute().size_full())
        });
        div().w_full().py_1().children(diagram)
    }
}

struct Diagram {
    image: Arc<Image>,
    width: f32,
    height: f32,
}

/// The natural size of a diagram, from its `viewBox`.
fn size(svg: &str) -> Option<(f32, f32)> {
    let (_, rest) = svg.split_once("viewBox=\"")?;
    let (value, _) = rest.split_once('"')?;
    let mut numbers = value.split_whitespace().skip(2).map(str::parse::<f32>);
    let (width, height) = (numbers.next()?.ok()?, numbers.next()?.ok()?);
    (width > 0. && height > 0.).then_some((width, height))
}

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
    // Without HTML labels, which GPUI's SVG renderer cannot draw.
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
    fn draws_labels_as_svg_text() {
        for dark in [false, true] {
            let out = svg("flowchart LR\nAlpha --> Beta", dark).unwrap();
            assert!(out.contains("Alpha") && out.contains("<text"), "{out}");
            assert!(!out.contains("<foreignObject"), "{out}");
        }
    }

    #[test]
    fn knows_the_size_of_a_diagram() {
        let out = svg("sequenceDiagram\n A->>B: hi", false).unwrap();
        let (width, height) = size(&out).unwrap();
        assert!(width > 100. && height > 100., "{width}x{height}");
    }

    #[test]
    fn colours_dark_pie_slices_to_be_seen() {
        let out = svg("pie\n \"a\" : 3\n \"b\" : 1", true).unwrap();
        assert!(out.contains("#3b5bdb") && out.contains("#a61e4d"), "{out}");
    }

    #[test]
    fn leaves_what_is_not_a_diagram() {
        assert_eq!(svg("not a diagram", false), None);
    }
}
