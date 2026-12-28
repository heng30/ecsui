#![doc = include_str!("../../../docs/encoded-glyphs.md")]

use super::{GlyphSurfaceRecord, GlyphSurfaceRecordError};
use crate::{
    PayloadLimits,
    font::GlyphMap,
    image::{
        ColorDescription, CoverageBudget, DecodeError, EncodedImageError, EncodedImageView,
        EncodedSections, ImageDecodePlan, ImageGroups, SurfaceDescriptor, SurfaceRequirements,
        UnitGroup,
    },
    media::MediaPayload,
};

impl GlyphSurfaceRecord {
    /// 解析并校验记录后，构造借用媒体区段的编码字形视图。
    ///
    /// # 参数
    /// - `media`: 提供编码区段的媒体负载
    /// - `map`: 与记录绑定的字形映射
    ///
    /// # 错误
    /// 记录不是编码存储、区段校验失败、映射不匹配、采样布局非 alpha 或编码视图解析失败时返回对应的 `EncodedGlyphError`。
    pub(crate) fn encoded_glyphs<'map, 'data>(
        self,
        media: MediaPayload<'data>,
        map: GlyphMap<'map>,
    ) -> Result<EncodedGlyphs<'map, 'data>, EncodedGlyphError> {
        if self.codings_section().is_none() {
            return Err(EncodedGlyphError::ExpectedEncodedStorage);
        }
        self.validate_sections(media)
            .map_err(EncodedGlyphError::Record)?;
        self.validate_map(map).map_err(EncodedGlyphError::Record)?;
        let layout = self.sample_layout();
        if !layout.is_alpha() {
            return Err(EncodedGlyphError::Record(
                GlyphSurfaceRecordError::UnsupportedLayout(layout),
            ));
        }
        let surface =
            SurfaceDescriptor::new(map.width(), map.height(), layout, ColorDescription::NONE)
                .expect("scalar glyph surface");
        let image = EncodedImageView::from_sections(
            media,
            surface,
            EncodedSections {
                codings: self
                    .codings_section()
                    .and_then(|index| media.get(usize::from(index))),
                data: media.get(usize::from(self.data_section())),
                records: self
                    .groups_section()
                    .and_then(|index| media.get(usize::from(index))),
                indexes: self
                    .index_section()
                    .and_then(|index| media.get(usize::from(index))),
                color_table: None,
            },
            None,
        )
        .map_err(EncodedGlyphError::Encoding)?;
        Ok(EncodedGlyphs { map, image })
    }
}

/// 借用型编码字形采样，共用静态图像的编码与覆盖率规则。
#[derive(Clone, Copy, Debug)]
pub struct EncodedGlyphs<'map, 'data> {
    map: GlyphMap<'map>,
    image: EncodedImageView<'data>,
}

impl<'map, 'data> EncodedGlyphs<'map, 'data> {
    /// 在共享图像预检中检查该编码视图。
    ///
    /// # 参数
    /// - `preflight`: 共享的栅格预检上下文
    ///
    /// # 错误
    /// 预检拒绝该视图时返回 `EncodedImageError`。
    pub(crate) fn preflight_in(
        self,
        preflight: &mut crate::image::RasterPreflight<'_>,
    ) -> Result<(), EncodedImageError> {
        preflight.image(self.image)
    }

    /// 返回绑定的字形映射。
    pub const fn map(self) -> GlyphMap<'map> {
        self.map
    }
    /// 返回字形数量。
    pub fn len(self) -> usize {
        self.map.len()
    }
    /// 判断字形映射是否为空。
    pub fn is_empty(self) -> bool {
        self.map.is_empty()
    }
    /// 返回编码分组数量。
    pub fn group_count(self) -> usize {
        self.image.group_count()
    }

    /// 声明的输入对齐，不代表实际地址适用性或编解码器支持。
    pub fn input_alignment(self) -> Result<crate::ByteAlignment, EncodedGlyphError> {
        self.image
            .input_alignment()
            .map_err(EncodedGlyphError::Encoding)
    }

    /// 保留所属负载的文件/Flash 偏移，用于分组校验。
    pub const fn with_file_offset(mut self, offset: u32) -> Self {
        self.image = self.image.with_file_offset(offset);
        self
    }

    /// 检查字形数量、静态覆盖率、标量语法与完整 DATA 完整性。
    /// 工作量与每单元内存上限沿用共享的图像预检契约。
    pub fn preflight(self, limits: &PayloadLimits) -> Result<(), EncodedGlyphError> {
        if self.len() > limits.max_font_glyphs() as usize {
            return Err(EncodedGlyphError::TooManyGlyphs {
                limit: limits.max_font_glyphs(),
                actual: self.len(),
            });
        }
        self.image
            .preflight(limits)
            .map_err(EncodedGlyphError::Encoding)
    }

    /// 在调用方存储中准备分组，并保留对应的字形映射。
    /// 容量错误会保留原有槽位；其它失败可能覆盖已用前缀。
    pub fn groups_into<'g>(
        self,
        workspace: &'g mut [Option<UnitGroup<'data>>],
        budget: &mut CoverageBudget,
    ) -> Result<GlyphGroups<'map, 'data, 'g>, EncodedGlyphError> {
        let groups = self
            .image
            .groups_into(workspace, budget)
            .map_err(EncodedGlyphError::Encoding)?;
        Ok(GlyphGroups {
            map: self.map,
            groups,
        })
    }
}

/// 绑定到单个字形映射的已准备编码分组，不拥有解码后的采样。
#[derive(Clone, Copy, Debug)]
pub struct GlyphGroups<'map, 'data, 'g> {
    map: GlyphMap<'map>,
    groups: ImageGroups<'data, 'g>,
}

impl<'data, 'g> GlyphGroups<'_, 'data, 'g> {
    /// 返回字形数量。
    pub fn len(self) -> usize {
        self.map.len()
    }
    /// 判断字形映射是否为空。
    pub fn is_empty(self) -> bool {
        self.map.is_empty()
    }
    /// 返回已准备的分组数量。
    pub const fn group_count(self) -> usize {
        self.groups.len()
    }

    /// 规划整个标量字形表面的重建。
    ///
    /// 这是保留一份不可变解码图集或 `GlyphMajor` 表面的渲染器所使用的常驻路径。
    /// 已准备分组与编码 DATA 保持借用；输出与编解码工作区仍由调用方拥有。
    pub fn decode_surface_plan(
        self,
        requirements: SurfaceRequirements,
        limits: &PayloadLimits,
    ) -> Result<ImageDecodePlan<'data, 'g>, EncodedGlyphError> {
        self.groups
            .decode_plan(requirements, limits)
            .map_err(EncodedGlyphError::Decode)
    }

    /// 通过共享单元预检与裁剪输出规划单个精确字形区域。
    /// 结果不借用映射元数据；编码 DATA 与已准备槽位保持借用。
    pub fn decode_plan(
        self,
        index: usize,
        requirements: SurfaceRequirements,
        limits: &PayloadLimits,
    ) -> Result<ImageDecodePlan<'data, 'g>, EncodedGlyphError> {
        let region = self
            .map
            .get(index)
            .ok_or(EncodedGlyphError::GlyphOutOfBounds {
                index,
                count: self.len(),
            })?;
        self.groups
            .decode_region_plan(region, requirements, limits)
            .map_err(EncodedGlyphError::Decode)
    }
}

/// 字形绑定非法、不支持的编码执行方式或请求超出上限。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EncodedGlyphError {
    ExpectedEncodedStorage,
    Record(GlyphSurfaceRecordError),
    Encoding(EncodedImageError),
    Decode(DecodeError),
    TooManyGlyphs { limit: u32, actual: usize },
    GlyphOutOfBounds { index: usize, count: usize },
}

#[cfg(test)]
mod tests;
