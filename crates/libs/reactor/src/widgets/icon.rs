use super::*;

/// An icon displayed by controls that accept a WinUI `IconElement` — buttons,
/// [`NavViewItem`]s, command-bar buttons, and [`SelectorBarItemDef`]s.
///
/// Construct one from a built-in [`Symbol`], an image URI, or a font glyph.
/// A bare [`Symbol`] converts into an `Icon` automatically (`impl Into<Icon>`),
/// so `.icon(Symbol::Home)` keeps working alongside `.icon(Icon::bitmap(...))`.
#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    /// A built-in system glyph from the [`Symbol`] enum (WinUI `SymbolIcon`).
    Symbol(Symbol),
    /// A raster image loaded from a URI — PNG, JPG, or other bitmap formats
    /// (WinUI `BitmapIcon`). Note that `BitmapIcon` does not render SVG; use an
    /// `ImageIcon` with an `SvgImageSource` for vector artwork.
    ///
    /// The URI may be an app package path (`ms-appx:///Assets/logo.png`) or an
    /// absolute `http(s)` URL. Rendered in full color (not tinted monochrome).
    Bitmap {
        /// The image URI.
        uri: String,
        /// Explicit width/height in effective pixels. `BitmapIcon`/`ImageIcon`
        /// have no intrinsic size of their own (unlike `SymbolIcon`/`FontIcon`,
        /// sized by `FontSize`) - left `None`, WinUI falls back to whatever
        /// the source image's own metadata implies, which for an SVG with
        /// `width="1em"` (no font context to resolve it against) renders far
        /// smaller than most callers want.
        size: Option<f64>,
    },
    /// A glyph from a font (WinUI `FontIcon`). When `family` is `None`, the
    /// control's default icon font is used.
    Font {
        /// The glyph to display, e.g. `"\u{E790}"`.
        glyph: String,
        /// The font family to select the glyph from, e.g. `"Segoe Fluent Icons"`.
        family: Option<String>,
    },
}

impl Icon {
    /// A built-in [`Symbol`] system icon.
    pub fn symbol(symbol: Symbol) -> Self {
        Self::Symbol(symbol)
    }

    /// A bitmap icon loaded from a URI (e.g. `ms-appx:///Assets/logo.png` or an
    /// `https://` URL).
    pub fn bitmap(uri: impl Into<String>) -> Self {
        Self::Bitmap { uri: uri.into(), size: None }
    }

    /// Sets an explicit width/height (effective pixels) for a [`Icon::Bitmap`].
    /// No-op on `Symbol`/`Font` icons, whose size instead follows the
    /// control's `FontSize`.
    pub fn with_size(mut self, size: f64) -> Self {
        if let Self::Bitmap { size: s, .. } = &mut self {
            *s = Some(size);
        }
        self
    }

    /// A font glyph rendered with the control's default icon font.
    pub fn font(glyph: impl Into<String>) -> Self {
        Self::Font {
            glyph: glyph.into(),
            family: None,
        }
    }

    /// A font glyph rendered with a specific font family.
    pub fn font_family(glyph: impl Into<String>, family: impl Into<String>) -> Self {
        Self::Font {
            glyph: glyph.into(),
            family: Some(family.into()),
        }
    }
}

impl From<Symbol> for Icon {
    fn from(symbol: Symbol) -> Self {
        Self::Symbol(symbol)
    }
}
