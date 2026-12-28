use super::{
    ChromaSiting, ColorDescription, ColorDescriptionError, ColorMatrix, ColorPrimaries, ColorRange,
    PlaneGeometries, PlaneGeometry, SampleLayout, TransferFunction,
};
use crate::wire::{read_u16_le, read_u32_le, write_u16_le, write_u32_le};

/// SURFACE 区段记录的固定字节长度。
pub(crate) const SURFACE_RECORD_LEN: usize = 32;

/// 附加在单个已解码表面描述符上的打开标志。
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SurfaceFlags(u16);

impl SurfaceFlags {
    /// 不包含任何标志位。
    pub const NONE: Self = Self(0);

    /// 用给定原始位模式构造标志，保留未知位。
    ///
    /// # 参数
    /// - `bits`: 原始标志位。
    ///
    /// # 返回值
    /// 返回保留全部位模式的标志值。
    pub const fn from_bits_retain(bits: u16) -> Self {
        Self(bits)
    }

    /// 返回标志的原始位模式。
    pub const fn bits(self) -> u16 {
        self.0
    }
}

/// 已解码的逻辑 IMAGE 表面。
///
/// 平面数量、角色、尺寸、采样深度与子采样均由 `sample_layout` 推导；
/// 它们不在本描述符中重复存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceDescriptor {
    width: u32,
    height: u32,
    sample_layout: SampleLayout,
    color: ColorDescription,
    flags: SurfaceFlags,
    pixel_aspect_num: u16,
    pixel_aspect_den: u16,
}

impl SurfaceDescriptor {
    /// 校验颜色描述后构造表面描述符，并赋予默认标志与 `1:1` 像素宽高比。
    ///
    /// # 参数
    /// - `width`: 表面宽度。
    /// - `height`: 表面高度。
    /// - `sample_layout`: 决定平面数量与几何的采样布局。
    /// - `color`: 颜色描述。
    ///
    /// # 返回值
    /// 成功时返回新构造的 `SurfaceDescriptor`。
    ///
    /// # 错误
    /// 颜色描述与采样布局不兼容时返回 `SurfaceError::Color`。
    pub fn new(
        width: u32,
        height: u32,
        sample_layout: SampleLayout,
        color: ColorDescription,
    ) -> Result<Self, SurfaceError> {
        color
            .validate_for(sample_layout)
            .map_err(SurfaceError::Color)?;
        Ok(Self {
            width,
            height,
            sample_layout,
            color,
            flags: SurfaceFlags::NONE,
            pixel_aspect_num: 1,
            pixel_aspect_den: 1,
        })
    }

    /// 返回表面宽度。
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 返回表面高度。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 替换表面宽高并返回自身。
    pub(super) const fn with_extent(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// 返回采样布局。
    pub const fn sample_layout(self) -> SampleLayout {
        self.sample_layout
    }

    /// 返回颜色描述。
    pub const fn color(self) -> ColorDescription {
        self.color
    }

    /// 返回打开标志。
    pub const fn flags(self) -> SurfaceFlags {
        self.flags
    }

    /// 返回像素宽高比 `(分子, 分母)`。
    pub const fn pixel_aspect(self) -> (u16, u16) {
        (self.pixel_aspect_num, self.pixel_aspect_den)
    }

    /// 设置打开标志并返回自身。
    pub const fn with_flags(mut self, flags: SurfaceFlags) -> Self {
        self.flags = flags;
        self
    }

    /// 设置像素宽高比并返回自身。
    ///
    /// # 参数
    /// - `numerator`: 宽高比分子，必须非零。
    /// - `denominator`: 宽高比分母，必须非零。
    ///
    /// # 返回值
    /// 成功时返回更新后的描述符。
    ///
    /// # 错误
    /// 分子或分母为零时返回 `SurfaceError::InvalidPixelAspect`。
    pub fn with_pixel_aspect(
        mut self,
        numerator: u16,
        denominator: u16,
    ) -> Result<Self, SurfaceError> {
        if numerator == 0 || denominator == 0 {
            return Err(SurfaceError::InvalidPixelAspect {
                numerator,
                denominator,
            });
        }
        self.pixel_aspect_num = numerator;
        self.pixel_aspect_den = denominator;
        Ok(self)
    }

    /// 返回推导出的平面数量；未知布局返回 0。
    pub const fn plane_count(self) -> u8 {
        match self.sample_layout.plane_count() {
            Some(count) => count,
            None => 0,
        }
    }

    /// 返回指定平面索引的平面几何；索引越界或布局未知时返回 `None`。
    pub const fn plane(self, index: u8) -> Option<PlaneGeometry> {
        self.sample_layout
            .plane_geometry(self.width, self.height, index)
    }

    /// 返回全部平面的几何信息。
    pub const fn planes(self) -> PlaneGeometries {
        self.sample_layout.planes(self.width, self.height)
    }

    /// 规范平面顺序下所有紧凑排列平面的总字节数；无法计算时返回 `None`。
    pub const fn tight_byte_len(self) -> Option<u32> {
        let mut index = 0;
        let mut total = 0u32;
        while index < self.plane_count() {
            let Some(plane) = self.plane(index) else {
                return None;
            };
            let Some(stride) = plane.minimum_stride() else {
                return None;
            };
            let Some(bytes) = stride.checked_mul(plane.height()) else {
                return None;
            };
            let Some(next) = total.checked_add(bytes) else {
                return None;
            };
            total = next;
            index += 1;
        }
        Some(total)
    }

    /// 解码一条固定宽度的 SURFACE 区段记录。
    ///
    /// 全零颜色元组会按布局默认值展开（仅 Alpha 与类 RGB 表面）；YUV 表面没有
    /// 隐式颜色默认值，会拒绝同样的全零元组。
    pub(crate) fn from_record(bytes: &[u8]) -> Result<Self, SurfaceRecordError> {
        if bytes.len() < SURFACE_RECORD_LEN {
            return Err(SurfaceRecordError::Truncated {
                needed: SURFACE_RECORD_LEN,
                available: bytes.len(),
            });
        }
        for offset in [17, 24, 25, 26, 27, 28, 29, 30, 31] {
            if bytes[offset] != 0 {
                return Err(SurfaceRecordError::ReservedNonZero { offset });
            }
        }

        let width = read_u32_le(bytes, 0).expect("complete surface record");
        let height = read_u32_le(bytes, 4).expect("complete surface record");
        let sample_layout =
            SampleLayout::new(read_u16_le(bytes, 8).expect("complete surface record"));
        let flags = SurfaceFlags::from_bits_retain(
            read_u16_le(bytes, 10).expect("complete surface record"),
        );
        let profile_id = read_u16_le(bytes, 18).expect("complete surface record");
        let stored_color = ColorDescription::new(
            ColorPrimaries::new(bytes[13]),
            TransferFunction::new(bytes[14]),
            ColorMatrix::new(bytes[15]),
            ColorRange::new(bytes[12]),
            ChromaSiting::new(bytes[16]),
            profile_id,
        );
        let color = if color_tuple_is_zero(stored_color) {
            default_color(sample_layout)
        } else {
            stored_color
        };
        let mut surface = Self::new(width, height, sample_layout, color)
            .map_err(SurfaceRecordError::InvalidSurface)?
            .with_flags(flags);

        let numerator = read_u16_le(bytes, 20).expect("complete surface record");
        let denominator = read_u16_le(bytes, 22).expect("complete surface record");
        if numerator != 0 || denominator != 0 {
            surface = surface
                .with_pixel_aspect(numerator, denominator)
                .map_err(SurfaceRecordError::InvalidSurface)?;
        }
        Ok(surface)
    }

    /// 把表面描述符编码为固定宽度的 SURFACE 区段记录，默认值写为零。
    pub(crate) fn encode_record(self) -> [u8; SURFACE_RECORD_LEN] {
        let mut record = [0; SURFACE_RECORD_LEN];
        write_u32_le(&mut record, 0, self.width);
        write_u32_le(&mut record, 4, self.height);
        write_u16_le(&mut record, 8, self.sample_layout.raw());
        write_u16_le(&mut record, 10, self.flags.bits());

        if self.color != default_color(self.sample_layout) {
            record[12] = self.color.range().raw();
            record[13] = self.color.primaries().raw();
            record[14] = self.color.transfer().raw();
            record[15] = self.color.matrix().raw();
            record[16] = self.color.chroma_siting().raw();
            write_u16_le(&mut record, 18, self.color.profile_id());
        }
        if self.pixel_aspect() != (1, 1) {
            write_u16_le(&mut record, 20, self.pixel_aspect_num);
            write_u16_le(&mut record, 22, self.pixel_aspect_den);
        }
        record
    }
}

/// 判断颜色描述的所有编码字段是否均为零。
fn color_tuple_is_zero(color: ColorDescription) -> bool {
    color.primaries().raw() == 0
        && color.transfer().raw() == 0
        && color.matrix().raw() == 0
        && color.range().raw() == 0
        && color.chroma_siting().raw() == 0
        && color.profile_id() == 0
}

/// 返回采样布局的默认颜色描述：Alpha 与 YUV 布局为零值，其余为 sRGB。
fn default_color(layout: SampleLayout) -> ColorDescription {
    if layout.is_alpha() || layout.is_yuv() {
        ColorDescription::NONE
    } else {
        ColorDescription::SRGB
    }
}

/// 无效的逻辑表面描述。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SurfaceError {
    Color(ColorDescriptionError),
    InvalidPixelAspect { numerator: u16, denominator: u16 },
}

/// 解码 SURFACE 区段记录时发生的失败。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SurfaceRecordError {
    Truncated { needed: usize, available: usize },
    ReservedNonZero { offset: usize },
    InvalidSurface(SurfaceError),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 直接调用 `encode_record` 编码表面描述符的测试辅助函数。
    fn encode(surface: SurfaceDescriptor) -> [u8; SURFACE_RECORD_LEN] {
        surface.encode_record()
    }

    /// 断言 `tight_byte_len` 汇总各推导平面的紧凑字节数（NV12 的 5x3 得 15 + 12）。
    #[test]
    fn tight_byte_len_sums_derived_plane_strides() {
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        assert_eq!(surface.tight_byte_len(), Some(15 + 12));
    }

    /// 断言平面数量与几何由采样布局推导而不存储计数，NV12 按 4:2:0 取整得到 160x91 色度平面。
    #[test]
    fn descriptor_derives_planes_without_storing_a_count() {
        let surface = SurfaceDescriptor::new(
            319,
            181,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        assert_eq!(surface.plane_count(), 2);
        assert_eq!(surface.planes().len(), 2);
        assert_eq!(
            (
                surface.plane(0).unwrap().width(),
                surface.plane(0).unwrap().height()
            ),
            (319, 181)
        );
        assert_eq!(
            (
                surface.plane(1).unwrap().width(),
                surface.plane(1).unwrap().height()
            ),
            (160, 91)
        );
    }

    /// 断言 sRGB 与 1:1 像素时线格式的 12 字节颜色与宽高比字段全为零，且可往返解码。
    #[test]
    fn common_srgb_and_square_pixels_use_zero_wire_defaults() {
        let surface =
            SurfaceDescriptor::new(48, 32, SampleLayout::RGBA8888, ColorDescription::SRGB).unwrap();
        let bytes = encode(surface);
        assert_eq!(&bytes[12..24], &[0; 12]);
        assert_eq!(SurfaceDescriptor::from_record(&bytes), Ok(surface));
    }

    /// 断言显式 YUV 颜色、标志与像素宽高比可以完整往返编码解码。
    #[test]
    fn explicit_yuv_color_and_pixel_aspect_round_trip() {
        let surface = SurfaceDescriptor::new(
            720,
            480,
            SampleLayout::I420,
            ColorDescription::BT709_YUV_LIMITED.with_profile_id(7),
        )
        .unwrap()
        .with_flags(SurfaceFlags::from_bits_retain(0xa501))
        .with_pixel_aspect(8, 9)
        .unwrap();
        let bytes = encode(surface);
        assert_eq!(bytes[12], ColorRange::LIMITED.raw());
        assert_eq!(bytes[15], ColorMatrix::BT709.raw());
        assert_eq!(bytes[16], ChromaSiting::LEFT.raw());
        assert_eq!(SurfaceDescriptor::from_record(&bytes), Ok(surface));
    }

    /// 断言 YUV 表面不能省略颜色解释：全零颜色元组会被拒绝。
    #[test]
    fn yuv_record_cannot_omit_color_interpretation() {
        let mut bytes = [0; SURFACE_RECORD_LEN];
        write_u32_le(&mut bytes, 0, 16);
        write_u32_le(&mut bytes, 4, 16);
        write_u16_le(&mut bytes, 8, SampleLayout::NV12.raw());
        assert_eq!(
            SurfaceDescriptor::from_record(&bytes),
            Err(SurfaceRecordError::InvalidSurface(SurfaceError::Color(
                ColorDescriptionError::MissingPrimaries
            )))
        );
    }

    /// 断言类型化表面会拒绝未知采样布局与零分母像素宽高比。
    #[test]
    fn unknown_layout_and_bad_aspect_are_rejected_from_typed_surfaces() {
        assert_eq!(
            SurfaceDescriptor::new(1, 1, SampleLayout::new(0x8001), ColorDescription::SRGB,),
            Err(SurfaceError::Color(
                ColorDescriptionError::UnknownSampleLayout(SampleLayout::new(0x8001))
            ))
        );

        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        assert_eq!(
            surface.with_pixel_aspect(1, 0),
            Err(SurfaceError::InvalidPixelAspect {
                numerator: 1,
                denominator: 0,
            })
        );
    }

    /// 断言记录长度不足与保留字节非零都会被检测出来。
    #[test]
    fn record_boundaries_and_reserved_bytes_are_checked() {
        let surface =
            SurfaceDescriptor::new(2, 2, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let bytes = encode(surface);
        for available in 0..SURFACE_RECORD_LEN {
            assert_eq!(
                SurfaceDescriptor::from_record(&bytes[..available]),
                Err(SurfaceRecordError::Truncated {
                    needed: SURFACE_RECORD_LEN,
                    available,
                })
            );
        }

        for offset in [17, 24, 25, 26, 27, 28, 29, 30, 31] {
            let mut reserved = bytes;
            reserved[offset] = 1;
            assert_eq!(
                SurfaceDescriptor::from_record(&reserved),
                Err(SurfaceRecordError::ReservedNonZero { offset })
            );
        }
    }
}
