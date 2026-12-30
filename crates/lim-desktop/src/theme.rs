//! Colours from the design. Amber means you are needed, blue marks the cursor
//! inside a column, and a project's own colour follows its work around.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, px, rgb};

use lim_proto::MarkColor;

use crate::config::Config;
use crate::project::Tint;

#[derive(Clone, Copy)]
pub struct Palette {
    pub chrome: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub ink: Hsla,
    pub ink2: Hsla,
    pub ink3: Hsla,
    pub edge: Hsla,
    pub line: Hsla,
    pub sel: Hsla,
    pub here: Hsla,
    pub needdot: Hsla,
    pub needbg: Hsla,
    /// Text that says you are needed.
    pub need: Hsla,
    pub bad: Hsla,
    /// Lines added, as a number.
    pub plus: Hsla,
    pub del: Hsla,
    pub add: Hsla,
    /// The words that changed, inside a `del` or `add` line.
    pub delw: Hsla,
    pub addw: Hsla,
    /// The colour of the project at hand, for what is filled with it.
    pub accent: Hsla,
    /// Text on `accent`.
    pub on: Hsla,
    /// In the order of [`MarkColor::ALL`].
    marks: [Hsla; 5],
    /// The same, dark enough to write on, and slate.
    projects: [Hsla; 6],
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let c = |light: u32, dk: u32| Hsla::from(rgb(if dark { dk } else { light }));
        Self {
            chrome: c(0xffffff, 0x17181b),
            surface: c(0xffffff, 0x17181b),
            raised: c(0xf3f4f6, 0x222428),
            ink: c(0x17191c, 0xeff0f2),
            ink2: c(0x4c525b, 0xb3b8c0),
            ink3: c(0x5f6670, 0x949aa4),
            edge: c(0xd5d8dc, 0x34373d),
            line: c(0xe7e9ec, 0x2a2d32),
            sel: c(0xe4e6e9, 0x2e3034),
            here: c(0x2f5fd0, 0x86a8ff),
            needdot: c(0xe07a10, 0xf0932f),
            needbg: c(0xfff5e9, 0x2d2318),
            need: c(0xa44e00, 0xf2b066),
            bad: c(0xb42318, 0xff8a80),
            plus: c(0x1a7f37, 0x6fd39a),
            del: c(0xfbe3e1, 0x47211f),
            add: c(0xddf1e1, 0x1c3a26),
            delw: c(0xf3b9b3, 0x7a3531),
            addw: c(0xa9dcb5, 0x2e6b41),
            accent: c(0x56606e, 0xa5adb8),
            on: c(0xffffff, 0x111315),
            marks: [
                c(0xc4332b, 0xff8a80),
                c(0x1f8a4c, 0x6fd39a),
                c(0x7c4dcc, 0xb99aff),
                c(0x0e7f8c, 0x5fd0dc),
                c(0xc0367c, 0xf58cc0),
            ],
            projects: [
                c(0xb03a30, 0xff8a80),
                c(0x17734a, 0x6fd39a),
                c(0x6b46b3, 0xb99aff),
                c(0x0f7180, 0x5fd0dc),
                c(0xad2f6d, 0xf58cc0),
                c(0x56606e, 0xa5adb8),
            ],
        }
    }

    pub fn mark(&self, color: MarkColor) -> Hsla {
        self.marks[color as usize]
    }

    /// With the colours of a project.
    pub fn of(self, tint: Tint) -> Self {
        let accent = match tint {
            Tint::Mark(color) => self.projects[color as usize],
            Tint::Slate => self.projects[MarkColor::ALL.len()],
        };
        Self { accent, ..self }
    }

    /// `part` of the project's colour over the surface.
    pub fn wash(&self, part: f32) -> Hsla {
        self.surface.blend(self.accent.opacity(part))
    }
}

/// The 16 colours a terminal program can name; the other 240 are fixed.
pub fn ansi(index: u8, dark: bool) -> Hsla {
    const LIGHT: [u32; 16] = [
        0x1c1d1f, 0xb42318, 0x1a7f37, 0x8a5a00, 0x2f5fd0, 0x8b3fb3, 0x0e7490, 0x8a9099, 0x5b6068,
        0xd1372b, 0x21924a, 0x9a6700, 0x4171e0, 0xa04fca, 0x1186a5, 0xb6bac1,
    ];
    const DARK: [u32; 16] = [
        0x5b6068, 0xff8a80, 0x7ee2a8, 0xf2c879, 0x86a8ff, 0xd8a6f5, 0x7dd3e8, 0xd5d7db, 0x8d929a,
        0xffa59d, 0x9ff0bf, 0xffdc9a, 0xa8c0ff, 0xe8c3fc, 0xa3e6f5, 0xffffff,
    ];
    let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * u32::from(v) };
    Hsla::from(rgb(match index {
        0..16 => (if dark { DARK } else { LIGHT })[usize::from(index)],
        16..232 => {
            let i = index - 16;
            level(i / 36) << 16 | level(i / 6 % 6) << 8 | level(i % 6)
        }
        232.. => (8 + 10 * u32::from(index - 232)) * 0x010101,
    }))
}

/// Points gpui-kit's own components (markdown, inputs, selection) at the palette.
pub fn apply(dark: bool, config: &Config, cx: &mut App) {
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let p = Palette::new(dark);
    let (ui, mono) = (config.ui_font.clone(), config.mono_font.clone());
    Theme::update(cx, move |t| {
        t.font_family = ui.into();
        t.mono_font_family = mono.into();
        t.font_size = px(13.);
        t.mono_font_size = px(12.5);
        t.radius = px(6.);
        t.shadow = false;
        t.focus_ring = false;
        t.background = p.surface;
        t.foreground = p.ink;
        t.muted = p.raised;
        t.muted_foreground = p.ink3;
        t.accent = p.raised;
        t.border = p.edge;
        t.input = p.edge;
        t.ring = p.here;
        t.caret = p.ink;
        t.selection = p.here.opacity(0.25);
        t.link = p.here;
    });
}
