use core::iter::FusedIterator;

use super::{
    AccessCapabilities, CoverageBudget, CoverageError, EncodedGroupError, SurfaceDescriptor,
    SurfaceRecordError, UNIT_GROUP_RECORD_LEN, UnitGroup,
};
use crate::ByteAlignment;
use crate::media::{
    CodingTable, CodingTableError, MediaPayload, MediaPayloadError, MediaSection, MediaSectionKind,
};
use crate::palette::ColorTableView;

mod decode;
mod encode;
mod groups;
mod layout;
mod scan;
#[cfg(test)]
use super::UnitGroupRecord;
pub(crate) use groups::{CodingRecords, GroupRecords, GroupSource};
pub use layout::{EncodedImageLayout, ImageGroupLayout};
pub use scan::EncodedImageScan;
mod preflight;
pub use decode::{DecodeError, ImageDecodePlan};
pub use encode::EncodedImageAsset;
pub(crate) use encode::StoragePlan;
pub use preflight::ImageValidation;
pub(crate) use preflight::Preflight;

#[cfg(test)]
mod sections_tests;
#[cfg(test)]
mod tests;

/// 借用的已编码 IMAGE 元数据；打开时不解码也不扫描 DATA。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncodedImageView<'a> {
    media: MediaPayload<'a>,
    surface: SurfaceDescriptor,
    codings: CodingTable<'a>,
    data: MediaSection<'a>,
    records: Option<MediaSection<'a>>,
    indexes: Option<MediaSection<'a>>,
    color_table: Option<ColorTableView<'a>>,
    file_offset: Option<u32>,
    checksum_bytes: u32,
}

/// 解析出的目录条目，不含与具体资源相关的选择策略。
pub(crate) struct EncodedSections<'a> {
    pub(crate) codings: Option<MediaSection<'a>>,
    pub(crate) data: Option<MediaSection<'a>>,
    pub(crate) records: Option<MediaSection<'a>>,
    pub(crate) indexes: Option<MediaSection<'a>>,
    pub(crate) color_table: Option<MediaSection<'a>>,
}

impl<'a> EncodedImageView<'a> {
    /// 返回底层载荷的原始字节切片。
    pub(crate) const fn payload_bytes(self) -> &'a [u8] {
        self.media.payload_bytes()
    }

    /// 从完整载荷字节打开已编码图像视图。
    pub fn open(payload: &'a [u8]) -> Result<Self, EncodedImageError> {
        let media = MediaPayload::open(payload).map_err(EncodedImageError::Media)?;
        Self::from_media(media, None)
    }
    /// 保留外层位置，供组准备期间做相对于文件的检查。
    pub fn open_at(payload: &'a [u8], file_offset: u32) -> Result<Self, EncodedImageError> {
        let media = MediaPayload::open(payload).map_err(EncodedImageError::Media)?;
        Self::from_media(media, Some(file_offset))
    }
    /// 返回底层媒体载荷视图。
    pub(crate) const fn media(self) -> MediaPayload<'a> {
        self.media
    }
    /// 返回表面描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }
    /// 返回编码表。
    pub const fn codings(self) -> CodingTable<'a> {
        self.codings
    }
    /// 返回调色板视图；没有调色板时为 `None`。
    pub const fn color_table(self) -> Option<ColorTableView<'a>> {
        self.color_table
    }

    /// 设置外层文件偏移后返回自身，供组准备做相对文件的对齐检查。
    pub(crate) const fn with_file_offset(mut self, offset: u32) -> Self {
        self.file_offset = Some(offset);
        self
    }
    /// 调用方工作区槽位数量，包含隐式的整表面组。
    pub fn group_count(self) -> usize {
        self.records
            .map_or(1, |records| records.bytes().len() / UNIT_GROUP_RECORD_LEN)
    }
    /// 校验 DATA 区段的完整性与校验和，通过时返回 `Ok`。
    pub fn validate_data(self) -> Result<(), EncodedImageError> {
        self.media.validate_data().map_err(EncodedImageError::Media)
    }

    /// 声明的组输入对齐最大值；隐式组为 1。
    ///
    /// 只扫描组记录，不展开单元，也不检查覆盖率、编解码器语法或实际的底层地址。
    pub fn input_alignment(self) -> Result<ByteAlignment, EncodedImageError> {
        self.layout().input_alignment()
    }

    /// 只借用编码、组与索引元数据；此视图不保留 DATA。
    pub fn layout(self) -> EncodedImageLayout<'a> {
        EncodedImageLayout::from_metadata(
            self.group_source().metadata().expect("checked DATA length"),
        )
    }

    /// 从媒体载荷扫描各区段并解析表面，构建已编码图像视图。
    pub(super) fn from_media(
        media: MediaPayload<'a>,
        file_offset: Option<u32>,
    ) -> Result<Self, EncodedImageError> {
        let mut sections = scan::ImageSections::default();
        for section in media.sections() {
            sections.accept(section, section.descriptor())?;
        }
        let surface = scan::parse_surface(
            sections
                .surface
                .ok_or(EncodedImageError::MissingSection(MediaSectionKind::SURFACE))?
                .bytes(),
        )?;
        Self::from_sections(
            media,
            surface,
            EncodedSections {
                codings: sections.codings,
                data: sections.data,
                records: sections.records,
                indexes: sections.indexes,
                color_table: sections.color_table,
            },
            file_offset,
        )
    }

    /// 从已解析的区段集合构建视图，校验编码表、组表长度与调色板。
    pub(crate) fn from_sections(
        media: MediaPayload<'a>,
        surface: SurfaceDescriptor,
        sections: EncodedSections<'a>,
        file_offset: Option<u32>,
    ) -> Result<Self, EncodedImageError> {
        let EncodedSections {
            codings,
            data,
            records,
            indexes,
            color_table,
        } = sections;
        let codings = CodingTable::open(
            codings
                .ok_or(EncodedImageError::MissingSection(MediaSectionKind::CODINGS))?
                .bytes(),
        )
        .map_err(EncodedImageError::Codings)?;
        let data = data.ok_or(EncodedImageError::MissingSection(MediaSectionKind::DATA))?;
        if let Some(records) = records {
            if records.bytes().is_empty() || records.bytes().len() % UNIT_GROUP_RECORD_LEN != 0 {
                return Err(EncodedImageError::InvalidGroupTableLength(
                    records.bytes().len(),
                ));
            }
        } else if codings.len() != 1 || indexes.is_some() {
            return Err(EncodedImageError::AmbiguousImplicitGroup);
        }
        if indexes.is_some_and(|section| section.bytes().is_empty()) {
            return Err(EncodedImageError::EmptyIndexSection);
        }
        let color_table = surface
            .read_color_table(color_table.map(|section| section.bytes()))
            .map_err(EncodedImageError::from)?;
        Ok(Self {
            media,
            surface,
            codings,
            data,
            records,
            indexes,
            color_table,
            file_offset,
            // 已校验互不相交的 DATA 跨度都位于 u32 载荷边界内。
            checksum_bytes: media
                .sections_of_kind(MediaSectionKind::DATA)
                .map(|section| section.descriptor().size())
                .sum(),
        })
    }

    /// 从当前视图的元数据组装组解析来源。
    fn group_source(self) -> GroupSource<'a> {
        GroupSource {
            surface: self.surface,
            codings: CodingRecords::Wire(self.codings),
            records: self.records.map_or(GroupRecords::Implicit, |section| {
                GroupRecords::Wire(section.bytes())
            }),
            data: self.data.bytes(),
            indexes: self.indexes.map_or(&[], |section| section.bytes()),
            file_offset: self.file_offset,
            data_offset: self.data.descriptor().offset(),
        }
    }

    /// 在调用方拥有的暂存区中准备精确的静态覆盖率，不进行分配。
    ///
    /// 容量错误会保留暂存区内容。其他失败可能覆写已使用前缀；只有返回句柄才保证组已准备好。
    /// 预算限制的是几何覆盖率工作，而非对已存元数据的线性解析。
    pub fn groups_into<'g>(
        self,
        workspace: &'g mut [Option<UnitGroup<'a>>],
        budget: &mut CoverageBudget,
    ) -> Result<ImageGroups<'a, 'g>, EncodedImageError> {
        let count = self.group_count();
        if workspace.len() < count {
            return Err(EncodedImageError::WorkspaceTooSmall {
                needed: count,
                available: workspace.len(),
            });
        }
        let workspace = &mut workspace[..count];
        workspace.fill(None);
        self.group_source()
            .visit_groups(None, |index, group| workspace[index] = Some(group))?;
        self.surface
            .validate_coverage_by(
                count,
                |index, _| Ok(workspace[index].expect("prepared group").layout()),
                budget,
            )
            .map_err(EncodedImageError::Coverage)?;
        Ok(ImageGroups {
            image: self,
            groups: workspace,
        })
    }

    /// 校验组与精确的静态覆盖率，但不存储组表。
    ///
    /// 不可变记录会在覆盖率检查期间重新解析。每次解析都会先计入一次记录访问、其 DATA 跨度
    /// 与完整的 UNIT_INDEX 字节数，再加上几何覆盖率工作。这是保守的工作量上界，不是读取
    /// 字节数或耗时。调用方预先准备的工作区可避免这些重复扫描。编解码器语法与 DATA 校验和
    /// 仍属于独立检查。
    pub fn validate_groups(self, budget: &mut CoverageBudget) -> Result<(), EncodedImageError> {
        self.layout().validate_groups(budget)
    }
}

/// 借用了调用方工作区与编码字节的已准备静态 IMAGE 组。
#[derive(Clone, Copy, Debug)]
pub struct ImageGroups<'a, 'g> {
    image: EncodedImageView<'a>,
    groups: &'g [Option<UnitGroup<'a>>],
}

impl<'a, 'g> ImageGroups<'a, 'g> {
    /// 返回底层已编码图像视图。
    pub const fn image(self) -> EncodedImageView<'a> {
        self.image
    }
    /// 返回组数量。
    pub const fn len(self) -> usize {
        self.groups.len()
    }
    /// 组数量为零时返回 `true`。
    pub const fn is_empty(self) -> bool {
        self.groups.is_empty()
    }
    /// 返回指定下标的组；越界或槽位为空时返回 `None`。
    pub fn get(self, index: usize) -> Option<UnitGroup<'a>> {
        self.groups.get(index).copied().flatten()
    }
    /// 返回按声明顺序遍历各组的迭代器。
    pub fn iter(self) -> ImageGroupIter<'a, 'g> {
        ImageGroupIter {
            groups: self.groups.iter(),
        }
    }

    /// 报告内置标量解码器实现的支持能力。
    ///
    /// 返回前会检查每个组。不支持的配置元数据会被报告，而不会读取已编码 DATA 或写入输出缓冲区。
    pub fn access_capabilities(self) -> Result<AccessCapabilities, EncodedImageError> {
        for (group, value) in self.iter().enumerate() {
            value
                .access_capabilities()
                .map_err(|error| EncodedImageError::Coding { group, error })?;
        }
        Ok(AccessCapabilities::encoded_image())
    }
    /// 验证相交的校验和覆盖范围，并返回实际校验的字节数。
    pub fn validate_unit(self, group: usize, ordinal: usize) -> Result<u32, EncodedImageError> {
        let unit = self
            .get(group)
            .ok_or(EncodedImageError::GroupOutOfBounds(group))?
            .get(ordinal)
            .ok_or(EncodedImageError::UnitOutOfBounds { group, ordinal })?;
        let base = self
            .image
            .data
            .descriptor()
            .offset()
            .checked_add(
                self.image
                    .group_source()
                    .metadata()?
                    .record(group)?
                    .data_range()
                    .start,
            )
            .ok_or(EncodedImageError::SizeOverflow)?;
        let range = unit.data_range();
        let start = base
            .checked_add(range.start)
            .ok_or(EncodedImageError::SizeOverflow)?;
        let end = base
            .checked_add(range.end)
            .ok_or(EncodedImageError::SizeOverflow)?;
        self.image
            .media
            .validate_data_range(start..end)
            .map_err(EncodedImageError::Media)
    }
}

#[derive(Clone, Debug)]
pub struct ImageGroupIter<'a, 'g> {
    groups: core::slice::Iter<'g, Option<UnitGroup<'a>>>,
}
impl<'a> Iterator for ImageGroupIter<'a, '_> {
    type Item = UnitGroup<'a>;
    /// 返回下一个已准备的组，迭代结束时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        self.groups
            .next()
            .map(|group| group.expect("prepared group"))
    }
    /// 跳过 `n` 个组并返回其后的组，越界时返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        self.groups
            .nth(n)
            .map(|group| group.expect("prepared group"))
    }
    /// 返回剩余组数量的下界与上界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.groups.size_hint()
    }
    /// 返回本迭代器剩余的组数量。
    fn count(self) -> usize {
        self.groups.len()
    }
    /// 消耗迭代器并返回最后一个组。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}
impl DoubleEndedIterator for ImageGroupIter<'_, '_> {
    /// 从尾部返回下一个已准备的组，迭代结束时返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        self.groups
            .next_back()
            .map(|group| group.expect("prepared group"))
    }
    /// 从尾部跳过 `n` 个组并返回其后的组，越界时返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        self.groups
            .nth_back(n)
            .map(|group| group.expect("prepared group"))
    }
}
impl ExactSizeIterator for ImageGroupIter<'_, '_> {
    /// 返回剩余组数量。
    fn len(&self) -> usize {
        self.groups.len()
    }
}
impl FusedIterator for ImageGroupIter<'_, '_> {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum EncodedImageError {
    Media(MediaPayloadError),
    Surface(SurfaceRecordError),
    Codings(CodingTableError),
    TooManyGroups {
        limit: u32,
        actual: usize,
    },
    TooManyUnits {
        limit: u32,
        actual: u64,
    },
    Coding {
        group: usize,
        error: super::UnitDecodeError,
    },
    Unit {
        group: usize,
        ordinal: usize,
        error: super::UnitDecodeError,
    },
    DecodedUnitTooLarge {
        group: usize,
        ordinal: usize,
        limit: usize,
        actual: usize,
    },
    MissingSection(MediaSectionKind),
    DuplicateSection(MediaSectionKind),
    SectionMustBeRequired(MediaSectionKind),
    UnknownRequiredSection(MediaSectionKind),
    UnexpectedSection(MediaSectionKind),
    SectionSizeMismatch {
        kind: MediaSectionKind,
        expected: usize,
        actual: usize,
    },
    MissingColorTable,
    UnexpectedColorTable,
    InvalidGroupTableLength(usize),
    EmptyIndexSection,
    AmbiguousImplicitGroup,
    WorkspaceTooSmall {
        needed: usize,
        available: usize,
    },
    Group {
        index: usize,
        error: EncodedGroupError,
    },
    ReferenceInStaticImage(usize),
    EmptyGroup(usize),
    GroupOutOfBounds(usize),
    UnitOutOfBounds {
        group: usize,
        ordinal: usize,
    },
    NonCanonicalDataRange {
        index: usize,
        expected_start: u32,
        actual_start: u32,
    },
    NonCanonicalIndexRange {
        index: usize,
        expected_start: u32,
        actual_start: u32,
    },
    UnreferencedData,
    UnreferencedIndexes,
    FileAddressUnaligned {
        index: usize,
        absolute_offset: u32,
        alignment: ByteAlignment,
    },
    Coverage(CoverageError),
    SizeOverflow,
}

impl From<super::color_table::ColorTableError> for EncodedImageError {
    /// 把调色板表错误映射为对应的图像错误。
    fn from(error: super::color_table::ColorTableError) -> Self {
        use super::color_table::ColorTableError;
        match error {
            ColorTableError::Missing => Self::MissingColorTable,
            ColorTableError::Unexpected => Self::UnexpectedColorTable,
            ColorTableError::SizeMismatch { expected, actual } => Self::SectionSizeMismatch {
                kind: MediaSectionKind::COLOR_TABLE,
                expected,
                actual,
            },
            ColorTableError::SizeOverflow => Self::SizeOverflow,
        }
    }
}
