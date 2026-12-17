use gpui::{Hsla, Rgba};
use theme::ThemeColors;

/// How the viewport draws meshes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shading {
    /// Lit surfaces.
    #[default]
    Solid,
    /// Lit surfaces with their feature edges drawn as lines.
    SolidWithEdges,
    /// Every triangle's edges, without surfaces.
    Wireframe,
    /// Every surface see-through, so that hidden parts show.
    XRay,
}

impl Shading {
    /// The mode `viewport::CycleShading` switches to.
    pub fn next(self) -> Self {
        match self {
            Self::Solid => Self::SolidWithEdges,
            Self::SolidWithEdges => Self::Wireframe,
            Self::Wireframe => Self::XRay,
            Self::XRay => Self::Solid,
        }
    }
}

/// How a viewport draws its scene, apart from the camera and the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub shading: Shading,
    /// Draws the back of surfaces in the palette's back-face colour, which
    /// shows holes and inverted triangles. Off, back faces look like fronts.
    pub show_back_faces: bool,
    /// From what fold an edge counts as a feature edge in
    /// [`Shading::SolidWithEdges`].
    pub edge_angle: EdgeAngle,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            shading: Shading::default(),
            show_back_faces: true,
            edge_angle: EdgeAngle::default(),
        }
    }
}

/// The viewport's colours, derived from the theme's existing tokens rather
/// than from new theme keys. Linear, premultiplied RGBA.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Palette {
    pub(crate) background: [f32; 4],
    /// For meshes whose instance has no colour of its own.
    pub(crate) model: [f32; 4],
    pub(crate) back_face: [f32; 4],
    pub(crate) edge: [f32; 4],
}

impl Palette {
    pub(crate) fn from_theme(colors: &ThemeColors) -> Self {
        let model = linear_rgba(colors.terminal_ansi_yellow.alpha(1.));
        let edge = [colors.text, colors.editor_background]
            .map(|color| linear_rgba(color.alpha(1.)))
            .into_iter()
            .max_by(|left, right| {
                let contrast = |color| (luminance(color) - luminance(model)).abs();
                contrast(*left).total_cmp(&contrast(*right))
            })
            .unwrap_or(model);
        Self {
            background: linear_rgba(colors.editor_background),
            model,
            back_face: linear_rgba(colors.terminal_ansi_magenta.alpha(1.)),
            edge,
        }
    }
}

/// Linear, premultiplied RGBA.
pub(crate) fn linear_rgba(color: Hsla) -> [f32; 4] {
    let Rgba { r, g, b, a } = color.into();
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    [linear(r) * a, linear(g) * a, linear(b) * a, a]
}

fn luminance([red, green, blue, _]: [f32; 4]) -> f32 {
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// The dihedral angle from which an edge counts as a feature edge, in whole
/// degrees from 1 (every fold) to 180 (only open and non-manifold edges).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EdgeAngle(u8);

impl EdgeAngle {
    pub const MIN: Self = Self(1);
    pub const MAX: Self = Self(180);

    /// The nearest representable angle to `degrees`.
    pub fn from_degrees(degrees: f32) -> Self {
        let clamped = degrees
            .round()
            .clamp(f32::from(Self::MIN.0), f32::from(Self::MAX.0));
        // NaN compares false everywhere and survives the clamp.
        if clamped.is_nan() {
            return Self::default();
        }
        Self(clamped as u8)
    }

    pub fn degrees(self) -> u8 {
        self.0
    }
}

impl Default for EdgeAngle {
    fn default() -> Self {
        Self(30)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_visits_every_shading_mode_and_comes_back() {
        let mut seen = vec![Shading::Solid];
        let mut shading = Shading::Solid.next();
        while shading != Shading::Solid {
            assert!(!seen.contains(&shading), "{shading:?} came twice");
            seen.push(shading);
            shading = shading.next();
        }
        assert_eq!(seen.len(), 4);
    }

    #[test]
    fn background_colours_become_linear_and_premultiplied() {
        assert_eq!(linear_rgba(gpui::black()), [0., 0., 0., 1.]);
        assert_eq!(linear_rgba(gpui::white()), [1., 1., 1., 1.]);
        let [red, green, blue, alpha] = linear_rgba(gpui::white().opacity(0.5));
        assert_eq!([red, green, blue, alpha], [0.5, 0.5, 0.5, 0.5]);
        let [gray, ..] = linear_rgba(gpui::hsla(0., 0., 0.5, 1.));
        assert!((gray - 0.214).abs() < 0.001, "{gray}");
    }

    #[test]
    fn the_palette_takes_theme_tokens_and_edges_contrast_with_the_model() {
        let mut colors = ThemeColors::dark();
        colors.editor_background = gpui::black();
        colors.text = gpui::white();
        colors.terminal_ansi_magenta = gpui::hsla(0.8, 0.6, 0.5, 0.7);

        colors.terminal_ansi_yellow = gpui::hsla(0.15, 0.9, 0.85, 1.);
        let light_model = Palette::from_theme(&colors);
        colors.terminal_ansi_yellow = gpui::hsla(0.15, 0.9, 0.15, 1.);
        let dark_model = Palette::from_theme(&colors);

        assert_eq!(light_model.background, [0., 0., 0., 1.]);
        assert_eq!(
            light_model.edge,
            [0., 0., 0., 1.],
            "dark edges on a light model"
        );
        assert_eq!(
            dark_model.edge,
            [1., 1., 1., 1.],
            "light edges on a dark model"
        );
        assert_eq!(light_model.back_face[3], 1., "surfaces are opaque");
    }

    #[test]
    fn edge_angles_round_and_stay_between_one_and_180_degrees() {
        assert_eq!(EdgeAngle::from_degrees(29.6).degrees(), 30);
        assert_eq!(EdgeAngle::from_degrees(0.).degrees(), 1);
        assert_eq!(EdgeAngle::from_degrees(-40.).degrees(), 1);
        assert_eq!(EdgeAngle::from_degrees(720.).degrees(), 180);
        assert_eq!(EdgeAngle::from_degrees(f32::NAN), EdgeAngle::default());
        assert_eq!(EdgeAngle::default().degrees(), 30);
    }
}
