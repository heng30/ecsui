use core::iter::FusedIterator;

use crate::ColorFormat;
use crate::format::minimum_stride_for_bits;

/// IMAGE 表面已解码采样排列的开放标识符。
///
/// 布局只描述分量打包与平面子采样。色度原色、传输函数、矩阵、取值范围和色度
/// 采样位置改由 [`super::ColorDescription`] 携带。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SampleLayout(u16);

impl SampleLayout {
    /// 容器显示提示中“无固定采样布局”的哨兵值，不能描述已解码表面。
    pub const NONE: Self = Self(0x00ff);

    /// 1 位索引色采样布局。
    pub const I1: Self = Self(0x0010);
    /// 2 位索引色采样布局。
    pub const I2: Self = Self(0x0011);
    /// 4 位索引色采样布局。
    pub const I4: Self = Self(0x0012);
    /// 8 位索引色采样布局。
    pub const I8: Self = Self(0x0013);

    /// 1 位 alpha 采样布局。
    pub const A1: Self = Self(0x0020);
    /// 2 位 alpha 采样布局。
    pub const A2: Self = Self(0x0021);
    /// 4 位 alpha 采样布局。
    pub const A4: Self = Self(0x0022);
    /// 8 位 alpha 采样布局。
    pub const A8: Self = Self(0x0023);

    /// 8 位亮度采样布局。
    pub const L8: Self = Self(0x0030);

    /// 16 位打包 RGB565 采样布局。
    pub const RGB565: Self = Self(0x0040);
    /// 字节交换后的 16 位打包 RGB565 采样布局。
    pub const RGB565_SWAPPED: Self = Self(0x0041);
    /// RGB565 颜色平面加独立的 8 位 alpha 平面。
    pub const RGB565_A8: Self = Self(0x0042);
    /// 24 位打包 RGB888 采样布局。
    pub const RGB888: Self = Self(0x0050);
    /// 32 位打包 XRGB8888 采样布局。
    pub const XRGB8888: Self = Self(0x0060);
    /// 32 位打包 RGBA8888 采样布局。
    pub const RGBA8888: Self = Self(0x0061);
    /// 32 位打包 BGRA8888 采样布局。
    pub const BGRA8888: Self = Self(0x0062);

    /// 8 位 4:2:0 平面，顺序为 Y、U、V。
    pub const I420: Self = Self(0x0100);
    /// 8 位 4:2:0 平面，顺序为 Y、V、U。
    pub const YV12: Self = Self(0x0101);
    /// 8 位 4:2:0 平面，顺序为 Y 与交错 UV。
    pub const NV12: Self = Self(0x0110);
    /// 8 位 4:2:0 平面，顺序为 Y 与交错 VU。
    pub const NV21: Self = Self(0x0111);
    /// 16 位 Y 样本中包含 10 个有效位，UV 为 32 位交错对。
    pub const P010: Self = Self(0x0112);
    /// 16 位 Y 样本与 32 位交错 UV 对。
    pub const P016: Self = Self(0x0113);

    /// 用给定原始值构造采样布局，不校验其是否为已知布局。
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// 返回原始 `u16` 布局标识符。
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// 将标量颜色格式映射为对应的采样布局。
    pub const fn from_color_format(format: ColorFormat) -> Self {
        Self(format.to_u8() as u16)
    }

    /// 当该布局能由原始 MIRX 打包/索引词汇表示时，返回对应的标量颜色格式，否则返回 `None`。
    pub const fn color_format(self) -> Option<ColorFormat> {
        if self.0 > u8::MAX as u16 {
            return None;
        }
        ColorFormat::from_u8(self.0 as u8)
    }

    /// 判断该布局是否为已定义并可解码的采样布局。
    pub const fn is_known(self) -> bool {
        self.color_format().is_some()
            || matches!(
                self,
                Self::I420 | Self::YV12 | Self::NV12 | Self::NV21 | Self::P010 | Self::P016
            )
    }

    /// 判断该布局是否为纯 alpha 通道布局（`A1`/`A2`/`A4`/`A8`）。
    pub const fn is_alpha(self) -> bool {
        matches!(self, Self::A1 | Self::A2 | Self::A4 | Self::A8)
    }

    /// 判断该布局是否为索引色布局（`I1`/`I2`/`I4`/`I8`）。
    pub const fn is_indexed(self) -> bool {
        matches!(self, Self::I1 | Self::I2 | Self::I4 | Self::I8)
    }

    /// 判断该布局是否为 YUV 平面或半平面布局。
    pub const fn is_yuv(self) -> bool {
        matches!(
            self,
            Self::I420 | Self::YV12 | Self::NV12 | Self::NV21 | Self::P010 | Self::P016
        )
    }

    /// 判断该布局是否支持按 source-over 规则进行 alpha 混合。
    pub(crate) const fn supports_source_over(self) -> bool {
        matches!(
            self,
            Self::A8
                | Self::L8
                | Self::RGB565
                | Self::RGB565_SWAPPED
                | Self::RGB888
                | Self::XRGB8888
                | Self::RGBA8888
                | Self::BGRA8888
                | Self::I420
                | Self::YV12
                | Self::NV12
                | Self::NV21
                | Self::P010
                | Self::P016
        )
    }

    /// 独立的 COLOR_TABLE 区段所需的表项数量；索引色格式返回 `Some`，非索引或未知布局返回 `None`。
    pub const fn color_table_entries(self) -> Option<u32> {
        match self.color_format() {
            Some(format) => format.palette_entries(),
            None => None,
        }
    }

    /// 已解码采样平面的数量，不包含独立的索引颜色表；未知布局返回 `None`。
    pub const fn plane_count(self) -> Option<u8> {
        if self.color_format().is_some() {
            return Some(if self.0 == Self::RGB565_A8.0 { 2 } else { 1 });
        }
        match self {
            Self::I420 | Self::YV12 => Some(3),
            Self::NV12 | Self::NV21 | Self::P010 | Self::P016 => Some(2),
            _ => None,
        }
    }

    /// 根据表面尺寸推导一个逻辑平面的几何信息。
    ///
    /// 未知布局以及超出已知布局范围的平面索引返回 `None`。奇数 4:2:0 尺寸会将
    /// 色度平面向上取整。
    pub const fn plane_geometry(
        self,
        surface_width: u32,
        surface_height: u32,
        plane_index: u8,
    ) -> Option<PlaneGeometry> {
        if let Some(format) = self.color_format() {
            if self.0 == Self::RGB565_A8.0 && plane_index == 1 {
                return Some(PlaneGeometry::new(
                    PlaneRole::ALPHA,
                    surface_width,
                    surface_height,
                    8,
                    0,
                    0,
                ));
            }
            if plane_index != 0 {
                return None;
            }
            let role = if self.is_indexed() {
                PlaneRole::INDEX
            } else if self.is_alpha() {
                PlaneRole::ALPHA
            } else if self.0 == Self::L8.0 {
                PlaneRole::LUMA
            } else {
                PlaneRole::PACKED_COLOR
            };
            return Some(PlaneGeometry::new(
                role,
                surface_width,
                surface_height,
                format.bits_per_pixel(),
                0,
                0,
            ));
        }

        let chroma_width = surface_width.div_ceil(2);
        let chroma_height = surface_height.div_ceil(2);
        match (self, plane_index) {
            (Self::I420 | Self::YV12 | Self::NV12 | Self::NV21, 0) => Some(PlaneGeometry::new(
                PlaneRole::LUMA,
                surface_width,
                surface_height,
                8,
                0,
                0,
            )),
            (Self::P010, 0) => Some(PlaneGeometry::new(
                PlaneRole::LUMA,
                surface_width,
                surface_height,
                16,
                0,
                0,
            )),
            (Self::P016, 0) => Some(PlaneGeometry::new(
                PlaneRole::LUMA,
                surface_width,
                surface_height,
                16,
                0,
                0,
            )),
            (Self::I420, 1) | (Self::YV12, 2) => Some(PlaneGeometry::new(
                PlaneRole::CHROMA_U,
                chroma_width,
                chroma_height,
                8,
                1,
                1,
            )),
            (Self::I420, 2) | (Self::YV12, 1) => Some(PlaneGeometry::new(
                PlaneRole::CHROMA_V,
                chroma_width,
                chroma_height,
                8,
                1,
                1,
            )),
            (Self::NV12, 1) => Some(PlaneGeometry::new(
                PlaneRole::CHROMA_UV,
                chroma_width,
                chroma_height,
                16,
                1,
                1,
            )),
            (Self::NV21, 1) => Some(PlaneGeometry::new(
                PlaneRole::CHROMA_VU,
                chroma_width,
                chroma_height,
                16,
                1,
                1,
            )),
            (Self::P010 | Self::P016, 1) => Some(PlaneGeometry::new(
                PlaneRole::CHROMA_UV,
                chroma_width,
                chroma_height,
                32,
                1,
                1,
            )),
            _ => None,
        }
    }

    /// 返回按顺序遍历由指定宽高派生出的所有平面几何信息的迭代器。
    pub const fn planes(self, width: u32, height: u32) -> PlaneGeometries {
        PlaneGeometries {
            layout: self,
            width,
            height,
            front: 0,
            back: match self.plane_count() {
                Some(count) => count,
                None => 0,
            },
        }
    }
}

impl From<ColorFormat> for SampleLayout {
    /// 将 `ColorFormat` 转换为对应的采样布局。
    fn from(format: ColorFormat) -> Self {
        Self::from_color_format(format)
    }
}

impl From<u16> for SampleLayout {
    /// 用原始 `u16` 值构造采样布局。
    fn from(value: u16) -> Self {
        Self::new(value)
    }
}

impl From<SampleLayout> for u16 {
    /// 提取采样布局的原始 `u16` 标识符。
    fn from(value: SampleLayout) -> Self {
        value.raw()
    }
}

/// 单个已解码平面的开放语义角色。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlaneRole(u8);

impl PlaneRole {
    /// 打包在一起的彩色分量平面。
    pub const PACKED_COLOR: Self = Self(1);
    /// 索引色索引值平面。
    pub const INDEX: Self = Self(2);
    /// 纯 alpha 平面。
    pub const ALPHA: Self = Self(3);
    /// 亮度（Y）平面。
    pub const LUMA: Self = Self(4);
    /// U 色度平面。
    pub const CHROMA_U: Self = Self(5);
    /// V 色度平面。
    pub const CHROMA_V: Self = Self(6);
    /// U、V 交错存储的色度平面。
    pub const CHROMA_UV: Self = Self(7);
    /// V、U 交错存储的色度平面。
    pub const CHROMA_VU: Self = Self(8);

    /// 用给定原始值构造平面角色，不校验其取值范围。
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// 返回平面角色的原始 `u8` 值。
    pub const fn raw(self) -> u8 {
        self.0
    }
}

/// 为单个已解码平面推导出的逻辑几何信息。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaneGeometry {
    role: PlaneRole,
    width: u32,
    height: u32,
    bits_per_element: u8,
    subsample_x_log2: u8,
    subsample_y_log2: u8,
}

impl PlaneGeometry {
    /// 返回将覆盖范围替换为指定宽高的同一平面几何副本。
    pub(super) const fn with_extent(self, width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..self
        }
    }

    /// 用指定角色、尺寸、元素位深和子采样指数构造平面几何信息。
    const fn new(
        role: PlaneRole,
        width: u32,
        height: u32,
        bits_per_element: u8,
        subsample_x_log2: u8,
        subsample_y_log2: u8,
    ) -> Self {
        Self {
            role,
            width,
            height,
            bits_per_element,
            subsample_x_log2,
            subsample_y_log2,
        }
    }

    /// 返回该平面的角色。
    pub const fn role(self) -> PlaneRole {
        self.role
    }

    /// 返回平面宽度，单位为平面元素。
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 返回平面高度，单位为行。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 单个平面元素存储的位数。
    ///
    /// 交错的 UV 元素同时包含两个色度分量，因此 NV12 这里为 16 位，P010/P016 为
    /// 32 位。
    pub const fn bits_per_element(self) -> u8 {
        self.bits_per_element
    }

    /// 返回水平方向子采样倍数的以 2 为底对数。
    pub const fn subsample_x_log2(self) -> u8 {
        self.subsample_x_log2
    }

    /// 返回垂直方向子采样倍数的以 2 为底对数。
    pub const fn subsample_y_log2(self) -> u8 {
        self.subsample_y_log2
    }

    /// 该逻辑平面完全紧凑排列时的最小行跨度（字节）。
    pub const fn minimum_stride(self) -> Option<u32> {
        minimum_stride_for_bits(self.width, self.bits_per_element)
    }

    /// 返回平面行尾部有效样本位对应的掩码，用于清除最后一个字节中的填充位。
    pub(super) const fn row_tail_mask(self) -> u8 {
        let used = (self.width % 8) * (self.bits_per_element as u32 % 8) % 8;
        if used == 0 { 0xff } else { 0xff << (8 - used) }
    }
}

/// 遍历由单个采样布局派生出的平面且不进行分配的迭代器。
#[derive(Clone, Debug)]
pub struct PlaneGeometries {
    layout: SampleLayout,
    width: u32,
    height: u32,
    front: u8,
    back: u8,
}

impl Iterator for PlaneGeometries {
    type Item = PlaneGeometry;

    /// 前进并返回下一个派生平面的几何信息，耗尽后返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.layout.plane_geometry(self.width, self.height, index)
    }

    /// 返回剩余平面数量的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::from(self.back - self.front);
        (remaining, Some(remaining))
    }
}

impl DoubleEndedIterator for PlaneGeometries {
    /// 从尾部移除并返回最后一个派生平面的几何信息，耗尽后返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.layout
            .plane_geometry(self.width, self.height, self.back)
    }
}

impl ExactSizeIterator for PlaneGeometries {}
impl FusedIterator for PlaneGeometries {}

#[cfg(test)]
mod tests {
    use super::*;

    /// 所有可映射为采样布局的标量 `ColorFormat` 列表，供测试遍历。
    const COLOR_FORMATS: [ColorFormat; 16] = [
        ColorFormat::I1,
        ColorFormat::I2,
        ColorFormat::I4,
        ColorFormat::I8,
        ColorFormat::A1,
        ColorFormat::A2,
        ColorFormat::A4,
        ColorFormat::A8,
        ColorFormat::L8,
        ColorFormat::RGB565,
        ColorFormat::RGB565Swapped,
        ColorFormat::RGB565A8,
        ColorFormat::RGB888,
        ColorFormat::XRGB8888,
        ColorFormat::RGBA8888,
        ColorFormat::BGRA8888,
    ];

    /// 验证标量格式映射回采样布局后仍沿用原有每像素位深与最小行跨度。
    #[test]
    fn scalar_formats_reuse_the_existing_bpp_and_stride_seam() {
        for format in COLOR_FORMATS {
            let layout = SampleLayout::from(format);
            assert_eq!(layout.color_format(), Some(format));
            let primary = layout.plane_geometry(13, 7, 0).unwrap();
            assert_eq!(primary.bits_per_element(), format.bits_per_pixel());
            assert_eq!(primary.minimum_stride(), format.minimum_stride(13));
        }
    }

    /// 验证索引布局的颜色表项数正确且颜色表不计入平面数组。
    #[test]
    fn indexed_layouts_keep_the_color_table_out_of_the_plane_array() {
        assert_eq!(SampleLayout::I1.color_table_entries(), Some(2));
        assert_eq!(SampleLayout::I4.color_table_entries(), Some(16));
        assert_eq!(SampleLayout::I8.color_table_entries(), Some(256));
        assert_eq!(SampleLayout::I8.plane_count(), Some(1));
        assert_eq!(
            SampleLayout::I8.plane_geometry(19, 11, 0).unwrap().role(),
            PlaneRole::INDEX
        );
        assert_eq!(SampleLayout::I8.plane_geometry(19, 11, 1), None);
    }

    /// 验证奇数尺寸的 4:2:0 布局会把色度平面宽高向上取整，并保持 I420/YV12 的平面顺序。
    #[test]
    fn odd_yuv420_dimensions_round_chroma_up() {
        let i420: alloc::vec::Vec<_> = SampleLayout::I420.planes(5, 3).collect();
        assert_eq!(i420.len(), 3);
        assert_eq!((i420[0].width(), i420[0].height()), (5, 3));
        assert_eq!((i420[1].width(), i420[1].height()), (3, 2));
        assert_eq!(i420[1].role(), PlaneRole::CHROMA_U);
        assert_eq!(i420[2].role(), PlaneRole::CHROMA_V);
        assert_eq!(i420[1].minimum_stride(), Some(3));

        let yv12: alloc::vec::Vec<_> = SampleLayout::YV12.planes(5, 3).collect();
        assert_eq!(yv12[1].role(), PlaneRole::CHROMA_V);
        assert_eq!(yv12[2].role(), PlaneRole::CHROMA_U);
    }

    /// 验证交错色度平面的元素位深与最小行跨度会同时计入两个分量。
    #[test]
    fn interleaved_chroma_stride_counts_both_components() {
        let nv12 = SampleLayout::NV12.plane_geometry(5, 3, 1).unwrap();
        assert_eq!((nv12.width(), nv12.height()), (3, 2));
        assert_eq!(nv12.bits_per_element(), 16);
        assert_eq!(nv12.minimum_stride(), Some(6));

        let p010 = SampleLayout::P010.plane_geometry(5, 3, 1).unwrap();
        assert_eq!(p010.bits_per_element(), 32);
        assert_eq!(p010.minimum_stride(), Some(12));
    }

    /// 验证 RGB565_A8 会派生颜色与 alpha 两个全分辨率平面。
    #[test]
    fn rgb565_a8_derives_two_full_resolution_planes() {
        let planes: alloc::vec::Vec<_> = SampleLayout::RGB565_A8.planes(7, 5).collect();
        assert_eq!(planes.len(), 2);
        assert_eq!(planes[0].role(), PlaneRole::PACKED_COLOR);
        assert_eq!(planes[0].minimum_stride(), Some(14));
        assert_eq!(planes[1].role(), PlaneRole::ALPHA);
        assert_eq!(planes[1].minimum_stride(), Some(7));
    }

    /// 验证未知布局不会被赋予任何平面数量或几何信息。
    #[test]
    fn unknown_layout_has_no_invented_geometry() {
        let unknown = SampleLayout::new(0x8a51);
        assert!(!unknown.is_known());
        assert_eq!(unknown.plane_count(), None);
        assert_eq!(unknown.plane_geometry(20, 10, 0), None);
        assert!(unknown.planes(20, 10).next().is_none());
    }
}
