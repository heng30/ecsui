use core::iter::FusedIterator;

mod rows;
mod transfer;
pub use rows::{PlaneAccessError, PlaneRows};
pub use transfer::SurfaceCopyError;

use super::{
    AccessCapabilities, ColorDescription, ImageEncodeError, PlaneMemoryLayout, RawImageAsset,
    RawImageView, SampleLayout, SurfaceDescriptor, SurfaceMemoryPlan, SurfacePlane,
};
use crate::palette::ColorTableView;
use crate::{ColorFormat, ImageView};

/// 所有可解码的采样布局最多包含三个平面。未知布局保持不透明，无法构造
/// `SurfaceDescriptor`。
pub(super) const MAX_PLANES: usize = 3;

/// 经过校验的解码像素，不依赖其所在的线格式布局。
///
/// 平面描述符内联存储。像素字节与索引色表保持借用，即使各平面位于不同分配区。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceView<'a> {
    surface: SurfaceDescriptor,
    planes: [Option<SurfacePlane<'a>>; MAX_PLANES],
    color_table: Option<ColorTableView<'a>>,
}

impl<'a> SurfaceView<'a> {
    /// 报告该已验证表面可用的直接采样访问能力。
    pub fn access_capabilities(self) -> AccessCapabilities {
        let has_linear_rows = self
            .planes()
            .all(|plane| plane.memory().flags().bits() == 0);
        AccessCapabilities::raw_surface(has_linear_rows)
    }

    /// 返回表面的几何与存储描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }

    /// 返回借用的索引色表视图；非索引格式返回 `None`。
    pub const fn color_table(self) -> Option<ColorTableView<'a>> {
        self.color_table
    }

    /// 返回采样布局声明的平面数量。
    pub const fn plane_count(self) -> u8 {
        self.surface.plane_count()
    }

    /// 返回指定序号的平面。
    ///
    /// # 参数
    /// - `index`: 从 0 开始的平面序号
    ///
    /// # 返回值
    /// 序号越界或平面缺失时返回 `None`。
    pub fn plane(self, index: u8) -> Option<SurfacePlane<'a>> {
        self.planes.get(usize::from(index)).copied().flatten()
    }

    /// 返回按采样布局顺序遍历所有平面的精确长度迭代器。
    pub fn planes(self) -> SurfacePlanes<'a> {
        SurfacePlanes {
            remaining: self.planes.into_iter(),
            len: usize::from(self.plane_count()),
        }
    }

    /// 检查各平面实际数据地址是否满足其声明的对齐要求。
    pub fn data_addresses_are_aligned(self) -> bool {
        self.planes().all(SurfacePlane::address_is_aligned)
    }

    /// 借用已校验的输出缓冲及其匹配的索引色表。
    pub(crate) fn from_plan(
        plan: SurfaceMemoryPlan,
        bytes: &'a [u8],
        color_table: Option<ColorTableView<'a>>,
    ) -> Self {
        Self {
            surface: plan.surface(),
            planes: core::array::from_fn(|index| {
                plan.plane(index as u8).map(|memory| SurfacePlane {
                    geometry: plan
                        .surface()
                        .plane(index as u8)
                        .expect("planned surface plane"),
                    memory,
                    bytes: memory.bytes(bytes).expect("validated output plane range"),
                })
            }),
            color_table,
        }
    }

    /// 从已验证的 `RawImageAsset` 构造表面视图。
    ///
    /// # 参数
    /// - `asset`: 已校验的原始图像资产
    ///
    /// # 返回值
    /// 借用资产平面与调色板数据的表面视图。
    pub(super) fn from_asset(asset: RawImageAsset<'_, 'a>) -> Self {
        let surface = asset.surface();
        let mut planes = [None; MAX_PLANES];
        let mut offset = 0;
        for (index, slot) in planes
            .iter_mut()
            .enumerate()
            .take(usize::from(surface.plane_count()))
        {
            let geometry = surface.plane(index as u8).expect("validated plane index");
            let memory = match asset.memory_layouts() {
                Some(memory) => memory[index],
                None => PlaneMemoryLayout::builder(geometry)
                    .with_data_offset(offset)
                    .build()
                    .expect("validated canonical plane"),
            };
            *slot = Some(SurfacePlane {
                geometry,
                memory,
                bytes: asset.planes()[index],
            });
            offset = memory.data_end();
        }
        Self {
            surface,
            planes,
            color_table: asset
                .color_table()
                .and_then(ColorTableView::from_rgba_bytes),
        }
    }
}

impl<'a> RawImageView<'a> {
    /// 借用已解码平面，不保留对线格式偏移的依赖。
    pub fn view(self) -> SurfaceView<'a> {
        SurfaceView {
            surface: self.surface(),
            planes: core::array::from_fn(|index| self.plane(index as u8)),
            color_table: self.color_table(),
        }
    }
}

impl<'a> ImageView<'a> {
    /// 通过通用表面模型暴露打包的 FLAT 或图集像素。
    pub fn surface(self) -> Result<SurfaceView<'a>, ImageEncodeError> {
        let layout = SampleLayout::from_color_format(self.format());
        let color = if layout.is_alpha() {
            ColorDescription::NONE
        } else {
            ColorDescription::SRGB
        };
        let surface = SurfaceDescriptor::new(self.width(), self.height(), layout, color)
            .expect("validated packed image surface");
        let main = PlaneMemoryLayout::builder(surface.plane(0).expect("main plane"))
            .with_stride(self.stride())
            .build()
            .map_err(|error| ImageEncodeError::InvalidPlaneLayout { index: 0, error })?;
        let planes = [self.main(), self.extra().unwrap_or(&[])];
        let mut memory = [main; 2];
        if self.format() == ColorFormat::RGB565A8 {
            memory[1] = PlaneMemoryLayout::builder(surface.plane(1).expect("alpha plane"))
                .with_data_offset(main.data_end())
                .build()
                .map_err(|error| ImageEncodeError::InvalidPlaneLayout { index: 1, error })?;
        }
        let count = usize::from(surface.plane_count());
        let mut asset =
            RawImageAsset::new(surface, &planes[..count]).with_memory_layouts(&memory[..count]);
        if let Some(table) = self.inline_palette() {
            asset = asset.with_color_table(table.as_bytes());
        }
        // FLAT 图像的总范围可能大于单个 IMAGE DATA 区段。
        // 构造表面前先校验这次转换。
        asset.view()
    }
}

/// 按采样布局顺序遍历已解码平面的精确长度迭代器。
#[derive(Clone, Debug)]
pub struct SurfacePlanes<'a> {
    remaining: core::array::IntoIter<Option<SurfacePlane<'a>>, MAX_PLANES>,
    len: usize,
}

impl<'a> Iterator for SurfacePlanes<'a> {
    type Item = SurfacePlane<'a>;

    /// 返回下一个存在的平面。
    fn next(&mut self) -> Option<Self::Item> {
        let plane = self.remaining.find_map(core::convert::identity)?;
        self.len -= 1;
        Some(plane)
    }

    /// 报告精确的剩余平面数量。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }
}

impl DoubleEndedIterator for SurfacePlanes<'_> {
    /// 从尾部返回上一个存在的平面。
    fn next_back(&mut self) -> Option<Self::Item> {
        let plane = self
            .remaining
            .by_ref()
            .rev()
            .find_map(core::convert::identity)?;
        self.len -= 1;
        Some(plane)
    }
}

impl ExactSizeIterator for SurfacePlanes<'_> {
    /// 返回剩余平面数量。
    fn len(&self) -> usize {
        self.len
    }
}

impl FusedIterator for SurfacePlanes<'_> {}

/// 提供给受校验 IMAGE 创作操作的借用解码像素。
///
/// 各实现返回已验证视图，不转移像素所有权。
pub trait ImageSource {
    /// 返回借用的已验证表面视图。
    ///
    /// # 错误
    /// 源数据无法表示为合法表面时返回 `ImagePayloadError`。
    fn view(&self) -> Result<SurfaceView<'_>, crate::ImagePayloadError>;
}

impl ImageSource for SurfaceView<'_> {
    /// 直接复制自身返回已验证表面视图。
    fn view(&self) -> Result<SurfaceView<'_>, crate::ImagePayloadError> {
        Ok(*self)
    }
}

impl ImageSource for RawImageAsset<'_, '_> {
    /// 借用资产内部平面构造已验证表面视图。
    fn view(&self) -> Result<SurfaceView<'_>, crate::ImagePayloadError> {
        RawImageAsset::view(*self).map_err(crate::ImagePayloadError::Surface)
    }
}

impl ImageSource for RawImageView<'_> {
    /// 借用原始图像视图的已解码平面返回表面视图。
    fn view(&self) -> Result<SurfaceView<'_>, crate::ImagePayloadError> {
        Ok(RawImageView::view(*self))
    }
}

impl<'a> SurfaceView<'a> {
    /// 在保留颜色、几何与物理存储要求的前提下，将表面投影到打包 FLAT/图集模型。
    pub fn packed(self) -> Option<ImageView<'a>> {
        let surface = self.surface();
        let format = surface.sample_layout().color_format()?;
        let expected_color = if surface.sample_layout().is_alpha() {
            ColorDescription::NONE
        } else {
            ColorDescription::SRGB
        };
        if surface.color() != expected_color
            || surface.flags().bits() != 0
            || surface.pixel_aspect() != (1, 1)
        {
            return None;
        }
        for plane in self.planes() {
            let memory = plane.memory();
            if memory.allocation_width() != plane.geometry().width()
                || memory.allocation_height() != plane.geometry().height()
                || memory.required_alignment() != crate::ByteAlignment::ONE
                || memory.flags().bits() != 0
            {
                return None;
            }
        }
        let main = self.plane(0)?;
        let extra = if format == ColorFormat::RGB565A8 {
            let alpha = self.plane(1)?;
            if alpha.memory().stride() != surface.width() {
                return None;
            }
            (!alpha.bytes().is_empty()).then_some(alpha.bytes())
        } else {
            self.color_table().map(|table| table.as_bytes())
        };
        Some(ImageView::from_validated_planes(
            crate::payload::image::ImageMeta {
                width: surface.width(),
                height: surface.height(),
                stride: main.memory().stride(),
                format,
            },
            main.bytes(),
            extra,
        ))
    }
}

impl<'a> RawImageView<'a> {
    /// 仅在 FLAT 能够保持其存储契约时，将打包表面投影为 `ImageView`。
    pub fn packed(self) -> Option<ImageView<'a>> {
        use crate::media::{MediaSectionFlags, MediaSectionKind};
        let media = self.media();
        if media.header().flags().unknown_bits() != 0
            || media.sections().any(|section| {
                let descriptor = section.descriptor();
                descriptor.flags() != MediaSectionFlags::REQUIRED
                    || !matches!(
                        descriptor.kind(),
                        MediaSectionKind::SURFACE
                            | MediaSectionKind::PLANES
                            | MediaSectionKind::COLOR_TABLE
                            | MediaSectionKind::DATA
                            | MediaSectionKind::INTEGRITY
                    )
            })
        {
            return None;
        }
        self.view().packed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::image::ImageMeta;

    /// 验证打包投影不会让封装层的承诺被降级为 FLAT。
    #[test]
    fn packed_projection_keeps_envelope_promises_out_of_flat_demotion() {
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let payload = RawImageAsset::new(surface, &[&[7]]).encode().unwrap();
        assert!(RawImageView::open(&payload).unwrap().packed().is_some());
        for (offset, value) in [(1, 0x80), (crate::media::MEDIA_HEADER_LEN + 2, 0x81)] {
            let mut changed = payload.clone();
            changed[offset] = value;
            super::super::test_support::refresh_crc(&mut changed);
            let raw = RawImageView::open(&changed).unwrap();
            assert_eq!(raw.view().plane(0).unwrap().bytes(), &[7]);
            assert!(raw.packed().is_none());
            let mut document = crate::Document::new();
            let id = document
                .push_raw(crate::document::RawChunkInput::new(
                    crate::ChunkType::IMAGE,
                    changed,
                ))
                .unwrap();
            document.set_primary(id).unwrap();
            assert_eq!(
                document.demote_to_flat(),
                Err(crate::document::EditError::NotRepresentableAsFlat)
            );
        }
    }

    /// 验证编码区段对原始访问保持不透明。
    #[test]
    fn coded_sections_stay_opaque_to_raw_access() {
        let surface =
            SurfaceDescriptor::new(1, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let mut payload = RawImageAsset::new(surface, &[&[7]]).encode().unwrap();
        payload[crate::media::MEDIA_HEADER_LEN] =
            crate::media::MediaSectionKind::CODINGS.raw() as u8;
        super::super::test_support::refresh_crc(&mut payload);
        assert!(crate::media::MediaPayload::open(&payload).is_ok());
        assert_eq!(
            RawImageView::open(&payload),
            Err(super::super::RawImageViewError::UnexpectedSection(
                crate::media::MediaSectionKind::CODINGS
            ))
        );
    }

    /// 验证解码视图在不复制像素的情况下长于临时元数据存活。
    #[test]
    fn decoded_view_outlives_temporary_metadata_without_copying_pixels() {
        let y = [1; 15];
        let uv = [2; 12];
        let surface = SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap();
        let view = {
            let planes: &[&[u8]] = &[&y, &uv];
            RawImageAsset::new(surface, planes).view().unwrap()
        };
        assert_eq!(view.plane(0).unwrap().bytes().as_ptr(), y.as_ptr());
        assert_eq!(view.plane(1).unwrap().bytes().as_ptr(), uv.as_ptr());
        let mut planes = view.planes();
        assert_eq!(planes.len(), 2);
        assert_eq!(planes.next_back().unwrap().bytes(), uv);
        assert_eq!(planes.next().unwrap().bytes(), y);
        assert_eq!(planes.len(), 0);
        assert_eq!(planes.next_back(), None);
        assert_eq!(planes.next(), None);
    }

    /// 验证打包格式的 alpha 平面与调色板是互不相同的表面组件。
    #[test]
    fn packed_alpha_and_palette_are_distinct_surface_components() {
        for format in [ColorFormat::RGB565A8, ColorFormat::I1] {
            let stride = format.minimum_stride(3).unwrap() + 2;
            let main = alloc::vec![0; (stride * 2) as usize];
            let extra = alloc::vec![0; format.extra_size(3, 2, stride).unwrap() as usize];
            let packed = ImageView::from_validated_planes(
                ImageMeta {
                    width: 3,
                    height: 2,
                    stride,
                    format,
                },
                &main,
                Some(&extra),
            );
            let view = packed.surface().unwrap();
            assert_eq!(view.plane(0).unwrap().memory().stride(), stride);
            assert_eq!(view.plane(0).unwrap().bytes().as_ptr(), main.as_ptr());
            if format == ColorFormat::RGB565A8 {
                assert_eq!(view.plane_count(), 2);
                assert_eq!(view.plane(1).unwrap().memory().stride(), 3);
                assert_eq!(view.plane(1).unwrap().bytes().as_ptr(), extra.as_ptr());
                assert!(view.color_table().is_none());
            } else {
                assert_eq!(view.plane_count(), 1);
                assert_eq!(
                    view.color_table().unwrap().as_bytes().as_ptr(),
                    extra.as_ptr()
                );
            }
        }
    }

    /// 验证所有已知采样布局的平面数都能装入内联平面元数据。
    #[test]
    fn every_known_layout_fits_inline_plane_metadata() {
        for id in 0..=u16::MAX {
            let layout = SampleLayout::new(id);
            if let Some(count) = layout.plane_count() {
                assert!(usize::from(count) <= MAX_PLANES);
            }
        }
    }
}
