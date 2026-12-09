/// Compact packed RGBA8 pixel matching HTML5 Canvas `ImageData` byte order directly.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Color32(pub [u8; 4]);

// SAFETY: Color32 is a #[repr(C)] transparent wrapper around [u8; 4] with no padding or uninit bytes.
unsafe impl bytemuck::Zeroable for Color32 {}
unsafe impl bytemuck::Pod for Color32 {}

impl Color32 {
    #[inline]
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }

    #[cfg(test)]
    #[inline]
    pub const fn from_rgba_unmultiplied(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    #[inline]
    pub const fn r(self) -> u8 {
        self.0[0]
    }

    #[inline]
    pub const fn g(self) -> u8 {
        self.0[1]
    }

    #[inline]
    pub const fn b(self) -> u8 {
        self.0[2]
    }

    #[inline]
    pub const fn to_array(self) -> [u8; 4] {
        self.0
    }
}
