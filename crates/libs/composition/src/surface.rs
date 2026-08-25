//! The Direct2D bridge surface.
//!
//! Direct2D drawing-surface interop, on both stacks: the classes are the same
//! WinRT shape in `Windows.UI.Composition` and `Microsoft.UI.Composition`, and
//! the COM interop underneath comes from the `interop` alias in `lib.rs`.

use super::*;

/// Direct2D-backed composition device that allocates drawing surfaces.
#[derive(Clone)]
pub struct CompositionGraphicsDevice(pub(crate) bindings::CompositionGraphicsDevice);

impl CompositionGraphicsDevice {
    /// Creates a drawing surface `width`x`height` pixels in size, using a
    /// premultiplied BGRA pixel format.
    pub fn create_drawing_surface(
        &self,
        width: f32,
        height: f32,
    ) -> Result<CompositionDrawingSurface> {
        let surface = self.0.CreateDrawingSurface(
            bindings::Size { width, height },
            bindings::DirectXPixelFormat::B8G8R8A8UIntNormalized,
            bindings::DirectXAlphaMode::Premultiplied,
        )?;
        CompositionDrawingSurface::new(surface)
    }
}

/// Composition surface that Direct2D content is drawn into.
#[derive(Clone)]
pub struct CompositionDrawingSurface {
    surface: bindings::CompositionDrawingSurface,
    interop: interop::ICompositionDrawingSurfaceInterop,
}

impl CompositionDrawingSurface {
    fn new(surface: bindings::CompositionDrawingSurface) -> Result<Self> {
        let interop = surface.cast()?;
        Ok(Self { surface, interop })
    }

    /// Begins drawing, returning the target and backing-atlas pixel offset.
    pub fn begin_draw<T: Interface>(&self) -> Result<(T, (i32, i32))> {
        let mut offset = interop::POINT::default();
        let object = unsafe { self.interop.BeginDraw::<T>(None, &mut offset)? };
        Ok((object, (offset.x, offset.y)))
    }

    /// Finishes drawing begun with [`begin_draw`](Self::begin_draw) and presents
    /// the surface contents.
    pub fn end_draw(&self) -> Result<()> {
        unsafe { self.interop.EndDraw().ok() }
    }

    /// Resizes the surface to `width`x`height` pixels.
    pub fn resize(&self, width: i32, height: i32) -> Result<()> {
        unsafe {
            self.interop
                .Resize(interop::SIZE {
                    cx: width,
                    cy: height,
                })
                .ok()
        }
    }

    /// The surface as the `ICompositionSurface` a surface brush paints with.
    pub(crate) fn as_surface(&self) -> bindings::ICompositionSurface {
        self.surface.cast().unwrap()
    }
}

/// How a surface is fitted into the visual it paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stretch {
    /// Paint the surface at its own pixel size, unscaled.
    None,
    /// Stretch the surface to the visual's size, ignoring aspect ratio.
    Fill,
    /// Scale the surface to fit inside the visual, keeping aspect ratio.
    Uniform,
    /// Scale the surface to cover the visual, keeping aspect ratio.
    UniformToFill,
}

impl From<Stretch> for bindings::CompositionStretch {
    fn from(stretch: Stretch) -> Self {
        match stretch {
            Stretch::None => Self::None,
            Stretch::Fill => Self::Fill,
            Stretch::Uniform => Self::Uniform,
            Stretch::UniformToFill => Self::UniformToFill,
        }
    }
}

/// Brush that paints a visual with a [`CompositionDrawingSurface`].
#[derive(Clone)]
pub struct CompositionSurfaceBrush(pub(crate) bindings::CompositionSurfaceBrush);

impl CompositionSurfaceBrush {
    /// Sets how the surface is fitted into the visual.
    ///
    /// A drawing surface is sized in physical pixels while a visual is sized in
    /// DIPs, so a surface allocated for the current display scale is painted
    /// pixel-for-pixel by [`Stretch::Fill`] and cropped by [`Stretch::None`].
    pub fn set_stretch(&self, stretch: Stretch) {
        self.0.SetStretch(stretch.into()).unwrap();
    }
}

impl Sealed for CompositionSurfaceBrush {}

impl Brush for CompositionSurfaceBrush {
    fn as_brush(&self) -> CompositionBrush {
        CompositionBrush(self.0.cast().unwrap())
    }
}
