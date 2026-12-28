use super::groups::{CodingRecords, GroupRecords, GroupSource};
use super::preflight::Preflight;
use alloc::vec::Vec;

use crate::{
    ByteAlignment,
    coding::CodingId,
    image::{
        GroupPlanes, GroupSelection, ImageEncodeError, ReferenceMode, SURFACE_RECORD_LEN,
        SurfaceDescriptor, UNIT_GROUP_RECORD_LEN, UnitGroup, UnitGroupRecord,
    },
    media::{
        CODING_RECORD_LEN, CodingRecord, CodingTable, DataIntegrity, INTEGRITY_RECORD_LEN,
        IntegrityRange, MEDIA_HEADER_LEN, MEDIA_SECTION_LEN, MEDIA_VERSION, MediaFlags,
        MediaSectionKind, UnitIndex, UnitIndexEncoding, UnitSelectionEncoding,
        index::UNIT_CHECKPOINT_INTERVAL, output::PayloadOutput,
        selection::SELECTION_CHECKPOINT_INTERVAL,
    },
    wire::write_u16_le,
};

#[cfg(test)]
mod tests;

/// 借用的单流或分组 IMAGE 创作输入。
///
/// 元数据校验不解码提供的字节，也不代表编解码器受支持。
/// 未知的非零编码标识仍可表示。配置语法由 [`Self::preflight`] 或
/// 已解析单元的解码计划单独检查。
///
/// ```
/// use ecsx::{coding::Rle, image::{
///     ColorDescription, EncodedImageAsset, EncodedImageView, SampleLayout, SurfaceDescriptor,
/// }};
///
/// let surface = SurfaceDescriptor::new(4, 2, SampleLayout::A8, ColorDescription::NONE).unwrap();
/// let codec = Rle::new();
/// let mut stream = [0; 16];
/// let len = codec.encode_into(&[42; 8], &mut stream).unwrap();
/// let asset = EncodedImageAsset::new(surface, codec.record(), &stream[..len]);
/// let mut payload = [0; 128];
/// let size = asset.encode_into(&mut payload).unwrap();
/// let image = EncodedImageView::open(&payload[..size]).unwrap();
/// assert_eq!(image.surface(), surface);
/// image.validate_data().unwrap();
/// ```
#[derive(Clone, Copy, Debug)]
pub struct EncodedImageAsset<'a> {
    surface: SurfaceDescriptor,
    codings: AssetCodings<'a>,
    groups: AssetGroups<'a>,
    indexes: &'a [u8],
    integrity: DataIntegrity<'a>,
    data: &'a [u8],
    color_table: Option<&'a [u8]>,
    input_alignment: ByteAlignment,
}

#[derive(Clone, Copy, Debug)]
enum AssetCodings<'a> {
    Single(CodingRecord<'a>),
    Shared(&'a [CodingRecord<'a>]),
    Table(CodingTable<'a>),
    Groups(&'a [UnitGroup<'a>]),
}

#[derive(Clone, Copy, Debug)]
enum AssetGroups<'a> {
    None,
    Authored(&'a [UnitGroup<'a>]),
    Records(&'a [UnitGroupRecord]),
}

#[derive(Clone, Copy)]
struct AuthoredGroupPlan {
    record: UnitGroupRecord,
    selection: Option<UnitSelectionEncoding>,
    ranges: Option<UnitIndexEncoding>,
    selection_len: usize,
    range_len: usize,
}

impl AuthoredGroupPlan {
    /// 为一个语义分组构造规范化记录与索引编码计划。
    ///
    /// # 参数
    /// - `surface`: 期望的表面描述符，必须与分组表面一致
    /// - `codings`: 用于查找分组编码序号的编码记录集合
    /// - `group_index`: 分组在资产中的序号，用于构造错误
    /// - `group`: 待规划的语义分组
    /// - `data_offset`: 该分组编码数据的起始偏移
    /// - `index_offset`: 该分组单元索引表的起始偏移
    ///
    /// # 返回值
    /// 返回包含规范化记录、选择/范围编码方式与索引长度的分组计划
    ///
    /// # 错误
    /// 表面不匹配、分组为空、编码序号溢出或长度计算溢出时返回 `ImageEncodeError`
    ///
    /// # Panic
    /// 已通过验证的选择或范围表长度在重复计算失败时会因 `expect` 而 panic
    fn new(
        surface: SurfaceDescriptor,
        codings: CodingRecords<'_>,
        group_index: usize,
        group: UnitGroup<'_>,
        data_offset: u32,
        index_offset: u32,
    ) -> Result<Self, ImageEncodeError> {
        if group.surface() != surface {
            return Err(ImageEncodeError::Preflight(
                super::EncodedImageError::Coverage(crate::image::CoverageError::SurfaceMismatch),
            ));
        }
        if group.is_empty() {
            return Err(ImageEncodeError::Preflight(
                super::EncodedImageError::EmptyGroup(group_index),
            ));
        }
        let coding_index = codings
            .index_of(group.coding())
            .ok_or(ImageEncodeError::SizeOverflow)?;
        let selection = Self::selection_encoding(group)?;
        let selection_len = selection.map_or(0, |encoding| {
            encoding
                .table_len(group.grid().len() as u32, group.len())
                .expect("validated selection size")
        });
        let ranges = Self::range_encoding(group)?;
        let range_len = ranges.map_or(0, |encoding| {
            encoding
                .table_len(group.len())
                .expect("validated range size")
        });
        let data_end = data_offset
            .checked_add(
                u32::try_from(group.data().len()).map_err(|_| ImageEncodeError::SizeOverflow)?,
            )
            .ok_or(ImageEncodeError::SizeOverflow)?;
        let mut record = UnitGroupRecord::new(coding_index, data_offset..data_end)
            .map_err(|_| ImageEncodeError::SizeOverflow)?
            .with_input_alignment(group.input_alignment())
            .with_reference(group.reference());
        if group.grid().len() != 1 {
            record = record.with_tiles(group.grid().tile_width(), group.grid().tile_height());
        }
        let all_planes = GroupPlanes::Joint((1 << surface.plane_count()) - 1);
        if group.planes() != all_planes {
            record = record.with_planes(group.planes());
        }
        if let Some(encoding) = selection {
            record = record
                .with_selection(match encoding {
                    UnitSelectionEncoding::List => GroupSelection::List(group.len() as u32),
                    UnitSelectionEncoding::Bitmap => GroupSelection::Bitmap,
                })
                .with_index_offset(index_offset);
        }
        if let Some(encoding) = ranges {
            record = record
                .with_index_encoding(encoding)
                .with_index_offset(index_offset);
        }
        Ok(Self {
            record,
            selection,
            ranges,
            selection_len,
            range_len,
        })
    }

    /// 为分组选择字节更小的单元选择编码；分组覆盖全部网格单元时省略选择表。
    ///
    /// # 参数
    /// - `group`: 待规划选择编码的语义分组
    ///
    /// # 返回值
    /// 返回 `Some` 选择的 `List` 或 `Bitmap` 编码；无需选择表时返回 `None`
    ///
    /// # 错误
    /// 选择表长度计算溢出时返回 `ImageEncodeError::SizeOverflow`
    fn selection_encoding(
        group: UnitGroup<'_>,
    ) -> Result<Option<UnitSelectionEncoding>, ImageEncodeError> {
        if group.len() == group.grid().len() {
            return Ok(None);
        }
        let list = UnitSelectionEncoding::List
            .table_len(group.grid().len() as u32, group.len())
            .map_err(|_| ImageEncodeError::SizeOverflow)?;
        let bitmap = UnitSelectionEncoding::Bitmap
            .table_len(group.grid().len() as u32, group.len())
            .map_err(|_| ImageEncodeError::SizeOverflow)?;
        Ok(Some(if bitmap < list {
            UnitSelectionEncoding::Bitmap
        } else {
            UnitSelectionEncoding::List
        }))
    }

    /// 为分组的单元索引选择最紧凑的范围编码方式。
    ///
    /// # 参数
    /// - `group`: 待规划单元索引的语义分组
    ///
    /// # 返回值
    /// 索引为空或所有长度固定时返回 `None`；否则返回选定的 `UnitIndexEncoding`
    ///
    /// # 错误
    /// 范围表长度计算溢出时返回 `ImageEncodeError::SizeOverflow`
    fn range_encoding(group: UnitGroup<'_>) -> Result<Option<UnitIndexEncoding>, ImageEncodeError> {
        let mut ranges = group.index().iter();
        let Some(first) = ranges.next() else {
            return Ok(None);
        };
        let first_len = first.end - first.start;
        let mut fixed = true;
        let mut adjacent = true;
        let mut fits_u16 = first_len <= u32::from(u16::MAX);
        let mut previous_end = first.end;
        for range in ranges {
            let len = range.end - range.start;
            fixed &= len == first_len;
            adjacent &= range.start == previous_end;
            fits_u16 &= len <= u32::from(u16::MAX);
            previous_end = range.end;
        }
        if fixed {
            return Ok(None);
        }
        let mut best = UnitIndexEncoding::Lengths32;
        let mut best_len = best
            .table_len(group.len())
            .map_err(|_| ImageEncodeError::SizeOverflow)?;
        if fits_u16 {
            let len = UnitIndexEncoding::Lengths16
                .table_len(group.len())
                .map_err(|_| ImageEncodeError::SizeOverflow)?;
            if len <= best_len {
                best = UnitIndexEncoding::Lengths16;
                best_len = len;
            }
        }
        if adjacent {
            let len = UnitIndexEncoding::Offsets
                .table_len(group.len())
                .map_err(|_| ImageEncodeError::SizeOverflow)?;
            if len < best_len {
                best = UnitIndexEncoding::Offsets;
            }
        }
        Ok(Some(best))
    }

    /// 返回该分组选择表与范围索引表的合计字节长度。
    fn index_len(self) -> usize {
        self.selection_len + self.range_len
    }
}

struct AuthoredGroupPlans<'a> {
    asset: EncodedImageAsset<'a>,
    position: usize,
    data_end: u32,
    index_end: u32,
}

impl Iterator for AuthoredGroupPlans<'_> {
    type Item = Result<AuthoredGroupPlan, ImageEncodeError>;

    /// 依次产出语义分组计划，并更新累计的数据结束偏移与索引结束偏移。
    ///
    /// # 返回值
    /// 逐个返回分组的计划结果；没有更多语义分组时返回 `None`
    fn next(&mut self) -> Option<Self::Item> {
        let groups = self.asset.authored_groups()?;
        let &group = groups.get(self.position)?;
        let data_start = match UnitIndex::aligned(self.data_end, group.input_alignment()) {
            Ok(start) => start,
            Err(_) => return Some(Err(ImageEncodeError::SizeOverflow)),
        };
        let plan = AuthoredGroupPlan::new(
            self.asset.surface,
            self.asset.codings.source(),
            self.position,
            group,
            data_start,
            self.index_end,
        );
        self.position += 1;
        match plan {
            Ok(plan) => {
                self.data_end = plan.record.data_range().end;
                match u32::try_from(plan.index_len())
                    .ok()
                    .and_then(|len| self.index_end.checked_add(len))
                {
                    Some(end) => self.index_end = end,
                    None => return Some(Err(ImageEncodeError::SizeOverflow)),
                }
                Some(Ok(plan))
            }
            Err(error) => Some(Err(error)),
        }
    }
}

impl<'a> AssetCodings<'a> {
    /// 将内部编码集合表示统一转换为 `CodingRecords` 视图。
    fn source(&self) -> CodingRecords<'_> {
        match self {
            Self::Single(record) => CodingRecords::Native(core::slice::from_ref(record)),
            Self::Shared(records) => CodingRecords::Native(records),
            Self::Table(table) => CodingRecords::Wire(*table),
            Self::Groups(groups) => CodingRecords::Groups(groups),
        }
    }
}

impl<'a> EncodedImageAsset<'a> {
    /// 定义一个覆盖整个表面的单流，并默认省略分组表。
    pub const fn new(surface: SurfaceDescriptor, coding: CodingRecord<'a>, data: &'a [u8]) -> Self {
        Self {
            surface,
            codings: AssetCodings::Single(coding),
            groups: AssetGroups::None,
            indexes: &[],
            integrity: DataIntegrity::Whole,
            data,
            color_table: None,
            input_alignment: ByteAlignment::ONE,
        }
    }

    /// 借用已验证的语义分组，并为其选择规范的线格式表。
    pub const fn from_groups(surface: SurfaceDescriptor, groups: &'a [UnitGroup<'a>]) -> Self {
        Self {
            surface,
            codings: AssetCodings::Groups(groups),
            groups: AssetGroups::Authored(groups),
            indexes: &[],
            integrity: DataIntegrity::Whole,
            data: &[],
            color_table: None,
            input_alignment: ByteAlignment::ONE,
        }
    }

    /// 使用共享编码表与原生分组记录构造资产，并引用调用方数据。
    ///
    /// # 参数
    /// - `surface`: 期望的表面描述符
    /// - `codings`: 借用的编码记录切片
    /// - `groups`: 借用的原生分组记录切片
    /// - `data`: 借用的编码数据字节
    ///
    /// # 返回值
    /// 返回使用共享编码与原生分组记录的 `EncodedImageAsset`
    pub(crate) const fn from_records(
        surface: SurfaceDescriptor,
        codings: &'a [CodingRecord<'a>],
        groups: &'a [UnitGroupRecord],
        data: &'a [u8],
    ) -> Self {
        Self {
            surface,
            codings: AssetCodings::Shared(codings),
            groups: AssetGroups::Records(groups),
            indexes: &[],
            integrity: DataIntegrity::Whole,
            data,
            color_table: None,
            input_alignment: ByteAlignment::ONE,
        }
    }

    /// 使用已打开的线格式编码表构造资产，并引用调用方数据。
    ///
    /// # 参数
    /// - `surface`: 期望的表面描述符
    /// - `codings`: 线格式编码表
    /// - `data`: 借用的编码数据字节
    ///
    /// # 返回值
    /// 返回使用线格式编码表的 `EncodedImageAsset`
    pub(crate) const fn from_codings(
        surface: SurfaceDescriptor,
        codings: CodingTable<'a>,
        data: &'a [u8],
    ) -> Self {
        Self {
            surface,
            codings: AssetCodings::Table(codings),
            groups: AssetGroups::None,
            indexes: &[],
            integrity: DataIntegrity::Whole,
            data,
            color_table: None,
            input_alignment: ByteAlignment::ONE,
        }
    }

    /// 替换资产使用的原生分组记录切片，并返回自身。
    pub(crate) const fn with_groups(mut self, groups: &'a [UnitGroupRecord]) -> Self {
        self.groups = AssetGroups::Records(groups);
        self
    }

    /// 设置资产使用的单元索引字节切片，并返回自身。
    pub(crate) const fn with_unit_index(mut self, bytes: &'a [u8]) -> Self {
        self.indexes = bytes;
        self
    }
    /// 选择整段 DATA 或调用方分区的 CRC 覆盖范围；不会手动提供校验和。
    pub const fn with_integrity(mut self, integrity: DataIntegrity<'a>) -> Self {
        self.integrity = integrity;
        self
    }
    /// 返回资产当前配置的 DATA 完整性模式。
    pub const fn integrity(self) -> DataIntegrity<'a> {
        self.integrity
    }
    /// 设置调色板 RGBA 字节，并返回自身。
    pub const fn with_color_table(mut self, rgba: &'a [u8]) -> Self {
        self.color_table = Some(rgba);
        self
    }
    /// 设置单流对齐要求。显式分组会各自声明对齐方式。
    /// 非默认覆盖与显式分组组合时会被拒绝。
    pub const fn with_input_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.input_alignment = alignment;
        self
    }
    /// 返回资产的表面描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }
    /// 返回按首次出现顺序去重后的编码记录迭代器。
    pub fn codings(
        &self,
    ) -> impl ExactSizeIterator<Item = CodingRecord<'_>>
    + DoubleEndedIterator
    + core::iter::FusedIterator
    + Clone {
        self.codings.source().iter()
    }
    /// 返回原生分组记录切片；资产不是由原生记录构造时返回 `None`（仅测试使用）。
    #[cfg(test)]
    pub(crate) const fn group_records(self) -> Option<&'a [UnitGroupRecord]> {
        match self.groups {
            AssetGroups::Records(groups) => Some(groups),
            _ => None,
        }
    }
    /// 返回资产使用的单元索引字节切片（仅测试使用）。
    #[cfg(test)]
    pub(crate) const fn unit_index(self) -> &'a [u8] {
        self.indexes
    }
    /// 返回资产引用的编码数据字节切片（仅测试使用）。
    #[cfg(test)]
    pub(crate) const fn data(self) -> &'a [u8] {
        self.data
    }
    /// 返回调色板 RGBA 字节切片（若已设置）。
    pub const fn color_table(self) -> Option<&'a [u8]> {
        self.color_table
    }

    /// 返回语义分组切片（仅当资产由语义分组构造时）。
    fn authored_groups(self) -> Option<&'a [UnitGroup<'a>]> {
        match self.groups {
            AssetGroups::Authored(groups) => Some(groups),
            _ => None,
        }
    }

    /// 创建从起始偏移遍历全部语义分组计划的迭代器。
    fn group_plans(self) -> AuthoredGroupPlans<'a> {
        AuthoredGroupPlans {
            asset: self,
            position: 0,
            data_end: 0,
            index_end: 0,
        }
    }

    /// 计算编码数据总长度，含语义分组之间的对齐填充；非语义分组资产直接返回数据长度。
    ///
    /// # 错误
    /// 对齐计算或长度转换溢出时返回 `ImageEncodeError::SizeOverflow`
    fn data_len(self) -> Result<usize, ImageEncodeError> {
        let Some(groups) = self.authored_groups() else {
            return Ok(self.data.len());
        };
        let mut end = 0u32;
        for group in groups {
            let start = UnitIndex::aligned(end, group.input_alignment())
                .map_err(|_| ImageEncodeError::SizeOverflow)?;
            end = start
                .checked_add(
                    u32::try_from(group.data().len())
                        .map_err(|_| ImageEncodeError::SizeOverflow)?,
                )
                .ok_or(ImageEncodeError::SizeOverflow)?;
        }
        Ok(end as usize)
    }

    /// 计算单元索引总长度；非语义分组资产返回已提供索引长度，否则累加各分组索引长度。
    ///
    /// # 错误
    /// 任一索引长度计算或累加溢出时返回 `ImageEncodeError::SizeOverflow`
    fn index_len(self) -> Result<usize, ImageEncodeError> {
        if self.authored_groups().is_none() {
            return Ok(self.indexes.len());
        }
        self.group_plans().try_fold(0usize, |len, plan| {
            len.checked_add(plan?.index_len())
                .ok_or(ImageEncodeError::SizeOverflow)
        })
    }

    /// 将单元索引写出到负载输出；语义分组资产按各分组选择与范围编码生成索引。
    ///
    /// # Panic
    /// 分组计划未通过先前校验或选择区间查找失败时会 panic
    fn write_indexes(self, output: &mut PayloadOutput<'_>) {
        let Some(groups) = self.authored_groups() else {
            output.write(self.indexes);
            return;
        };
        for (&group, plan) in groups.iter().zip(self.group_plans()) {
            let plan = plan.expect("validated authored group");
            if let Some(encoding) = plan.selection {
                match encoding {
                    UnitSelectionEncoding::List => {
                        for cell in group.selection().iter() {
                            output.write(&cell.to_le_bytes());
                        }
                    }
                    UnitSelectionEncoding::Bitmap => {
                        let cells = group.grid().len();
                        for block in 0..cells.div_ceil(SELECTION_CHECKPOINT_INTERVAL) {
                            let before = (block * SELECTION_CHECKPOINT_INTERVAL) as u32;
                            let count = group.selection().range(0..before).unwrap().len() as u32;
                            output.write(&count.to_le_bytes());
                        }
                        for byte_index in 0..cells.div_ceil(8) {
                            let mut bits = 0u8;
                            for bit in 0..8 {
                                let cell = byte_index * 8 + bit;
                                if cell < cells && group.selection().contains(cell as u32) {
                                    bits |= 1 << bit;
                                }
                            }
                            output.write(&[bits]);
                        }
                    }
                }
            }
            if let Some(encoding) = plan.ranges {
                match encoding {
                    UnitIndexEncoding::Offsets => {
                        output.write(&0u32.to_le_bytes());
                        for range in group.index().iter() {
                            output.write(&range.end.to_le_bytes());
                        }
                    }
                    UnitIndexEncoding::Lengths16 | UnitIndexEncoding::Lengths32 => {
                        for (ordinal, range) in group.index().iter().enumerate() {
                            if ordinal % UNIT_CHECKPOINT_INTERVAL == 0 {
                                output.write(&range.start.to_le_bytes());
                            }
                        }
                        for range in group.index().iter() {
                            let len = range.end - range.start;
                            match encoding {
                                UnitIndexEncoding::Lengths16 => {
                                    output.write(&(len as u16).to_le_bytes());
                                }
                                UnitIndexEncoding::Lengths32 => output.write(&len.to_le_bytes()),
                                UnitIndexEncoding::Offsets => unreachable!(),
                            }
                        }
                    }
                }
            }
        }
    }

    /// 将编码数据写到输出；语义分组资产在各分组对齐位置写入并填充间隙。
    ///
    /// # Panic
    /// 分组对齐布局未通过先前校验时会因 `expect` 而 panic
    fn write_data(self, output: &mut PayloadOutput<'_>) {
        let Some(groups) = self.authored_groups() else {
            output.write(self.data);
            return;
        };
        let base = output.position();
        let mut end = 0u32;
        for group in groups {
            let start = UnitIndex::aligned(end, group.input_alignment())
                .expect("validated authored DATA layout");
            output.pad_to(base + start as usize);
            output.write(group.data());
            end = start + group.data().len() as u32;
        }
    }

    /// 计算指定 DATA 字节范围的 CRC32；语义分组资产会把对齐填充字节按零计入。
    ///
    /// # 参数
    /// - `range`: 相对 DATA 起始的字节范围
    ///
    /// # 返回值
    /// 该范围的 CRC32 校验和
    ///
    /// # Panic
    /// 数据范围越界或分组对齐布局未通过校验时会 panic
    fn data_crc(self, range: core::ops::Range<u32>) -> u32 {
        let Some(groups) = self.authored_groups() else {
            return crate::crc32(&self.data[range.start as usize..range.end as usize]);
        };
        let mut crc = crate::crc32::Crc32::new();
        let mut end = 0u32;
        const ZERO: [u8; 64] = [0; 64];
        for group in groups {
            let start = UnitIndex::aligned(end, group.input_alignment())
                .expect("validated authored DATA layout");
            let gap_start = end.max(range.start);
            let gap_end = start.min(range.end);
            let mut gap = gap_end.saturating_sub(gap_start) as usize;
            while gap != 0 {
                let size = gap.min(ZERO.len());
                crc.update(&ZERO[..size]);
                gap -= size;
            }
            let group_end = start + group.data().len() as u32;
            let data_start = start.max(range.start);
            let data_end = group_end.min(range.end);
            if data_start < data_end {
                crc.update(
                    &group.data()[(data_start - start) as usize..(data_end - start) as usize],
                );
            }
            end = group_end;
            if end >= range.end {
                break;
            }
        }
        crc.finish()
    }
    /// 返回校验后的 DATA 对齐要求，由全部分组推导；空的隐式流需要 1 字节对齐。
    pub fn input_alignment(self) -> Result<ByteAlignment, ImageEncodeError> {
        Ok(Plan::metadata(self)?.alignment)
    }

    /// 在完成元数据校验后返回精确负载长度，不进行样本解码。
    pub fn encoded_len(self) -> Result<usize, ImageEncodeError> {
        Ok(Plan::new(self)?.payload_len)
    }

    /// 在分配前校验元数据、标量语法与资源上限。
    ///
    /// 工作量包括等价编码读取器的分组/单元检查，以及包含填充在内的规范输出跨度。
    /// 不分配负载、解码样本或分组表。仅底层编码只检查元数据而不检查配置支持；
    /// 这个显式关卡用于接纳类型化文档编辑。
    pub fn preflight(self, limits: &crate::PayloadLimits) -> Result<(), ImageEncodeError> {
        let mut preflight = Preflight::new(limits, 0).map_err(ImageEncodeError::Preflight)?;
        let group_count = match self.groups {
            AssetGroups::Authored(groups) => groups.len(),
            AssetGroups::Records(groups) => groups.len(),
            AssetGroups::None => 1,
        };
        let minimum = (self.codings().len() as u64)
            .checked_mul(CODING_RECORD_LEN as u64)
            .and_then(|len| len.checked_add(group_count as u64 * UNIT_GROUP_RECORD_LEN as u64))
            .and_then(|len| {
                (self.integrity.partitions().map_or(0, <[u32]>::len) as u64)
                    .checked_mul(INTEGRITY_RECORD_LEN as u64)
                    .and_then(|size| len.checked_add(size))
            })
            .ok_or(ImageEncodeError::SizeOverflow)?;
        if minimum > limits.max_raster_work() {
            return Err(ImageEncodeError::Preflight(
                super::EncodedImageError::Coverage(crate::image::CoverageError::BudgetExceeded),
            ));
        }
        let plan = Plan::metadata(self)?;
        let storage = plan.storage();
        preflight
            .spend(plan.payload_len as u64)
            .map_err(ImageEncodeError::Preflight)?;
        storage.preflight_in(&mut preflight)?;
        preflight
            .spend(plan.data_len as u64)
            .map_err(ImageEncodeError::Preflight)
    }

    /// 在所有边界检查通过后写出规范元数据与提供的 DATA。
    /// 出错时保留输出不变；成功时保留未使用的尾部。
    pub fn encode_into(self, output: &mut [u8]) -> Result<usize, ImageEncodeError> {
        let plan = Plan::new(self)?;
        if output.len() < plan.payload_len {
            return Err(ImageEncodeError::BufferTooSmall {
                needed: plan.payload_len,
                available: output.len(),
            });
        }
        let len = plan.payload_len;
        plan.emit(PayloadOutput::buffer(&mut output[..len]));
        Ok(len)
    }
    /// 恰好分配一个负载；其后备指针不保证额外对齐。
    pub fn encode(self) -> Result<Vec<u8>, ImageEncodeError> {
        let plan = Plan::new(self)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(plan.payload_len)
            .map_err(|_| ImageEncodeError::AllocationFailed)?;
        output.resize(plan.payload_len, 0);
        plan.emit(PayloadOutput::buffer(&mut output));
        Ok(output)
    }
    /// 比较完整规范字节，包括元数据与 DATA 校验和。
    pub fn matches_payload(self, payload: &[u8]) -> Result<bool, ImageEncodeError> {
        let plan = Plan::new(self)?;
        Ok(payload.len() == plan.payload_len && plan.emit(PayloadOutput::comparison(payload)))
    }
}

struct Plan<'a> {
    asset: EncodedImageAsset<'a>,
    coding_len: usize,
    integrity_len: usize,
    section_count: u16,
    group: Option<UnitGroupRecord>,
    alignment: ByteAlignment,
    index_len: usize,
    data_len: usize,
    data_offset: usize,
    payload_len: usize,
}
impl<'a> Plan<'a> {
    /// 校验资产元数据并验证分组存储，返回构建完成的计划。
    ///
    /// # 错误
    /// 元数据、完整性、分组表或分组布局校验失败，或尺寸溢出时返回 `ImageEncodeError`
    fn new(asset: EncodedImageAsset<'a>) -> Result<Self, ImageEncodeError> {
        let plan = Self::metadata(asset)?;
        plan.storage().validate()?;
        Ok(plan)
    }

    /// 根据资产元数据计算区段数量、各段长度、数据偏移与总负载长度，不验证分组存储。
    ///
    /// # 错误
    /// 存储规划、完整性区段长度或尺寸计算失败时返回 `ImageEncodeError`
    fn metadata(asset: EncodedImageAsset<'a>) -> Result<Self, ImageEncodeError> {
        let storage = StoragePlan::new(asset)?;
        let group = storage.group;
        let alignment = storage.alignment;
        let coding_len = storage.coding_len;
        let index_len = storage.index_len;
        let data_len = storage.data_len;
        let integrity_len = asset
            .integrity
            .section_len(data_len)
            .map_err(ImageEncodeError::Integrity)?;
        let group_len = storage.group_len()?;
        let section_count = 3
            + u16::from(storage.has_group_section())
            + u16::from(index_len != 0)
            + u16::from(asset.integrity.partitions().is_some())
            + u16::from(asset.color_table.is_some());
        let metadata_len = (MEDIA_HEADER_LEN
            + usize::from(section_count) * MEDIA_SECTION_LEN
            + SURFACE_RECORD_LEN)
            .checked_add(coding_len)
            .and_then(|len| len.checked_add(group_len))
            .and_then(|len| len.checked_add(index_len))
            .and_then(|len| len.checked_add(asset.color_table.map_or(0, <[u8]>::len)))
            .and_then(|len| len.checked_add(integrity_len))
            .ok_or(ImageEncodeError::SizeOverflow)?;
        let data_offset = UnitIndex::aligned(
            u32::try_from(metadata_len).map_err(|_| ImageEncodeError::SizeOverflow)?,
            alignment,
        )
        .map_err(|_| ImageEncodeError::SizeOverflow)? as usize;
        let payload_len = data_offset
            .checked_add(data_len)
            .and_then(|len| len.checked_add(asset.integrity.trailer_len()))
            .ok_or(ImageEncodeError::SizeOverflow)?;
        u32::try_from(payload_len).map_err(|_| ImageEncodeError::SizeOverflow)?;
        Ok(Self {
            asset,
            coding_len,
            integrity_len,
            section_count,
            group,
            alignment,
            index_len,
            data_len,
            data_offset,
            payload_len,
        })
    }

    /// 从计划构建共享元数据字段的 `StoragePlan`。
    fn storage(&self) -> StoragePlan<'a> {
        StoragePlan {
            asset: self.asset,
            coding_len: self.coding_len,
            group: self.group,
            alignment: self.alignment,
            index_len: self.index_len,
            data_len: self.data_len,
        }
    }
    /// 按规范顺序向输出写出头部、区段目录、元数据、校验和与 DATA。
    ///
    /// # 返回值
    /// 在比较模式下返回输出是否与预期字节一致，其他模式下返回写入结果
    ///
    /// # Panic
    /// 计划中的分组表大小、完整性分区或分组记录未通过先前校验时会 panic
    fn emit(self, mut output: PayloadOutput<'_>) -> bool {
        let mut header = [0; MEDIA_HEADER_LEN];
        header[0] = MEDIA_VERSION;
        if self.asset.integrity.partitions().is_some() {
            header[1] = MediaFlags::INDEXED_INTEGRITY.bits();
        }
        write_u16_le(&mut header, 2, self.section_count);
        output.header(&header);
        let surface_offset = MEDIA_HEADER_LEN + usize::from(self.section_count) * MEDIA_SECTION_LEN;
        output.section(
            MediaSectionKind::SURFACE,
            surface_offset,
            SURFACE_RECORD_LEN,
        );
        let mut offset = surface_offset + SURFACE_RECORD_LEN;
        output.section(MediaSectionKind::CODINGS, offset, self.coding_len);
        offset += self.coding_len;
        let storage = self.storage();
        if storage.has_group_section() {
            let size = storage.group_len().expect("validated group table size");
            output.section(MediaSectionKind::UNIT_GROUPS, offset, size);
            offset += size;
        }
        if self.index_len != 0 {
            output.section(MediaSectionKind::UNIT_INDEX, offset, self.index_len);
            offset += self.index_len;
        }
        if let Some(table) = self.asset.color_table {
            output.section(MediaSectionKind::COLOR_TABLE, offset, table.len());
            offset += table.len();
        }
        if self.asset.integrity.partitions().is_some() {
            output.section(MediaSectionKind::INTEGRITY, offset, self.integrity_len);
        }
        output.section(MediaSectionKind::DATA, self.data_offset, self.data_len);
        output.write(&self.asset.surface.encode_record());
        storage.emit_metadata(&mut output);
        if let Some(table) = self.asset.color_table {
            output.write(table);
        }
        let mut start = 0;
        for &end in self.asset.integrity.partitions().unwrap_or(&[]) {
            let checksum = self.asset.data_crc(start..end);
            let range = IntegrityRange::new(
                self.data_offset as u32 + start..self.data_offset as u32 + end,
                checksum,
            )
            .expect("validated integrity partition");
            output.write(&range.encode_record());
            start = end;
        }
        output.pad_to(self.data_offset);
        output.begin_data(self.asset.integrity);
        self.asset.write_data(&mut output);
        debug_assert_eq!(
            output.position() + self.asset.integrity.trailer_len(),
            self.payload_len
        );
        output.finish()
    }
}

/// 与资源无关的编码存储，不包含 IMAGE 头部或 SURFACE 主体。
#[derive(Clone, Copy)]
pub(crate) struct StoragePlan<'a> {
    asset: EncodedImageAsset<'a>,
    coding_len: usize,
    group: Option<UnitGroupRecord>,
    alignment: ByteAlignment,
    index_len: usize,
    data_len: usize,
}

impl<'a> StoragePlan<'a> {
    /// 校验资产元数据并计算与资源无关的编码存储布局。
    ///
    /// # 错误
    /// 调色板缺失或长度不符、语义分组表为空、隐式编码不是恰好一个、编码为 `RAW`、
    /// 分组构建失败、完整性区段非法、索引/数据长度溢出或对齐元数据无效时返回错误
    ///
    /// # Panic
    /// 已验证只有一个编码或隐式分组范围有效时，内部 `expect` 仍假定该不变式
    pub(crate) fn new(asset: EncodedImageAsset<'a>) -> Result<Self, ImageEncodeError> {
        asset
            .surface
            .read_color_table(asset.color_table)
            .map_err(ImageEncodeError::from)?;
        if matches!(asset.groups, AssetGroups::Authored([])) {
            return Err(ImageEncodeError::Preflight(
                super::EncodedImageError::InvalidGroupTableLength(0),
            ));
        }
        let group = if !matches!(asset.groups, AssetGroups::None) {
            if asset.input_alignment != ByteAlignment::ONE {
                return Err(ImageEncodeError::ConflictingAlignment);
            }
            None
        } else {
            let source = asset.codings.source();
            if source.len() != 1 {
                return Err(ImageEncodeError::Preflight(
                    super::EncodedImageError::AmbiguousImplicitGroup,
                ));
            }
            let coding = source.get(0).expect("single coding");
            if coding.id() == CodingId::RAW {
                return Err(ImageEncodeError::UnexpectedCoding(CodingId::RAW));
            }
            let group = UnitGroup::builder(asset.surface, coding, asset.data)
                .with_input_alignment(asset.input_alignment)
                .build()
                .map_err(ImageEncodeError::Group)?;
            (!group.is_empty() && asset.input_alignment != ByteAlignment::ONE).then(|| {
                UnitGroupRecord::new(0, 0..asset.data.len() as u32)
                    .expect("validated group range")
                    .with_input_alignment(asset.input_alignment)
            })
        };
        let coding_len = asset
            .codings
            .source()
            .encoded_len()
            .map_err(ImageEncodeError::Codings)?;
        let index_len = asset.index_len()?;
        let data_len = asset.data_len()?;
        asset
            .integrity
            .section_len(data_len)
            .map_err(ImageEncodeError::Integrity)?;
        let mut plan = Self {
            asset,
            coding_len,
            group,
            alignment: ByteAlignment::ONE,
            index_len,
            data_len,
        };
        plan.alignment = match plan.asset.groups {
            AssetGroups::Authored(groups) => {
                groups.iter().fold(ByteAlignment::ONE, |alignment, group| {
                    alignment.max(group.input_alignment())
                })
            }
            _ => plan
                .source()
                .metadata()
                .map_err(ImageEncodeError::Preflight)?
                .input_alignment()
                .map_err(ImageEncodeError::Preflight)?,
        };
        Ok(plan)
    }

    /// 返回原生分组记录切片；隐式分组返回临时记录的借用，语义分组返回 `None`。
    fn records(&self) -> Option<&[UnitGroupRecord]> {
        match self.asset.groups {
            AssetGroups::Records(groups) => Some(groups),
            AssetGroups::None => self.group.as_ref().map(core::slice::from_ref),
            AssetGroups::Authored(_) => None,
        }
    }

    /// 返回分组记录数量；语义分组与原生记录取切片长度，隐式分组按是否存在记录计 0 或 1。
    pub(crate) fn group_record_count(&self) -> usize {
        match self.asset.groups {
            AssetGroups::Authored(groups) => groups.len(),
            AssetGroups::Records(groups) => groups.len(),
            AssetGroups::None => usize::from(self.group.is_some()),
        }
    }

    /// 判断输出是否包含 `UNIT_GROUPS` 区段。
    fn has_group_section(&self) -> bool {
        match self.asset.groups {
            AssetGroups::Authored(_) | AssetGroups::Records(_) => true,
            AssetGroups::None => self.group.is_some(),
        }
    }

    /// 计算分组记录区段字节长度。
    ///
    /// # 错误
    /// 乘法溢出时返回 `ImageEncodeError::SizeOverflow`
    fn group_len(&self) -> Result<usize, ImageEncodeError> {
        self.group_record_count()
            .checked_mul(UNIT_GROUP_RECORD_LEN)
            .ok_or(ImageEncodeError::SizeOverflow)
    }

    /// 构造用于遍历分组的 `GroupSource`，要求资产不是语义分组。
    ///
    /// # Panic
    /// 资产为语义分组时在调试构建中触发 `debug_assert`
    pub(crate) fn source(&self) -> GroupSource<'_> {
        debug_assert!(!matches!(self.asset.groups, AssetGroups::Authored(_)));
        GroupSource {
            surface: self.asset.surface,
            codings: self.asset.codings.source(),
            records: self
                .records()
                .map_or(GroupRecords::Implicit, GroupRecords::Native),
            data: self.asset.data,
            indexes: self.asset.indexes,
            file_offset: None,
            data_offset: 0,
        }
    }

    /// 验证资产分组布局：语义分组需非空且使用独立引用模式，否则遍历原生/隐式分组校验。
    ///
    /// # 错误
    /// 分组表为空、语义分组使用了引用模式，或分组遍历校验失败时返回错误
    pub(crate) fn validate(&self) -> Result<(), ImageEncodeError> {
        if let Some(groups) = self.asset.authored_groups() {
            if groups.is_empty() {
                return Err(ImageEncodeError::Preflight(
                    super::EncodedImageError::InvalidGroupTableLength(0),
                ));
            }
            for (index, plan) in self.asset.group_plans().enumerate() {
                plan?;
                if groups[index].reference() != ReferenceMode::Independent {
                    return Err(ImageEncodeError::Preflight(
                        super::EncodedImageError::ReferenceInStaticImage(index),
                    ));
                }
            }
            Ok(())
        } else {
            self.source()
                .visit_groups(None, |_, _| {})
                .map_err(ImageEncodeError::Preflight)
        }
    }

    /// 验证资产分组布局，并允许分组使用引用模式。
    ///
    /// # 错误
    /// 分组表为空或分组遍历校验失败时返回错误
    pub(crate) fn validate_with_references(&self) -> Result<(), ImageEncodeError> {
        if let Some(groups) = self.asset.authored_groups() {
            if groups.is_empty() {
                return Err(ImageEncodeError::Preflight(
                    super::EncodedImageError::InvalidGroupTableLength(0),
                ));
            }
            for plan in self.asset.group_plans() {
                plan?;
            }
            Ok(())
        } else {
            self.source()
                .visit_groups_with_references(None, |_, _| {})
                .map_err(ImageEncodeError::Preflight)
        }
    }

    /// 将资产分组计入预检预算，并按语义分组或隐式/原生分组执行相应预检。
    ///
    /// # 错误
    /// 超出预检资源上限或分组预检失败时返回 `ImageEncodeError`
    pub(crate) fn preflight_in(
        &self,
        preflight: &mut Preflight<'_>,
    ) -> Result<(), ImageEncodeError> {
        if let Some(groups) = self.asset.authored_groups() {
            preflight
                .add_groups(groups.len())
                .map_err(ImageEncodeError::Preflight)?;
            preflight
                .native_groups(self.asset.surface, groups)
                .map_err(ImageEncodeError::Preflight)
        } else {
            let source = self.source();
            preflight
                .add_groups(
                    source
                        .metadata()
                        .map_err(ImageEncodeError::Preflight)?
                        .group_count(),
                )
                .map_err(ImageEncodeError::Preflight)?;
            preflight
                .groups(source)
                .map_err(ImageEncodeError::Preflight)
        }
    }

    /// 返回计划的 DATA 对齐要求。
    pub(crate) const fn alignment(self) -> ByteAlignment {
        self.alignment
    }

    /// 返回计划的编码数据长度。
    pub(crate) const fn data_len(self) -> usize {
        self.data_len
    }

    /// 返回计划的编码表长度。
    pub(crate) const fn coding_len(self) -> usize {
        self.coding_len
    }

    /// 返回计划的单元索引长度。
    pub(crate) const fn index_len(self) -> usize {
        self.index_len
    }

    /// 按顺序访问每个 `UnitGroupRecord`：语义分组从计划生成，其余来自记录切片。
    ///
    /// # 错误
    /// 语义分组计划生成失败时返回 `ImageEncodeError`
    pub(crate) fn visit_group_records(
        &self,
        mut visit: impl FnMut(UnitGroupRecord),
    ) -> Result<(), ImageEncodeError> {
        match self.asset.groups {
            AssetGroups::Authored(_) => {
                for plan in self.asset.group_plans() {
                    visit(plan?.record);
                }
            }
            _ => {
                for &record in self.records().into_iter().flatten() {
                    visit(record);
                }
            }
        }
        Ok(())
    }

    /// 将单元索引写入长度恰好等于计划索引长度的输出缓冲区。
    ///
    /// # Panic
    /// 输出缓冲区长度与计划索引长度不一致时在调试构建中触发 `debug_assert_eq!`
    pub(crate) fn write_index_into(&self, output: &mut [u8]) {
        debug_assert_eq!(output.len(), self.index_len);
        self.asset.write_indexes(&mut PayloadOutput::buffer(output));
    }

    /// 将编码数据写入长度恰好等于计划数据长度的输出缓冲区。
    ///
    /// # Panic
    /// 输出缓冲区长度与计划数据长度不一致时在调试构建中触发 `debug_assert_eq!`
    pub(crate) fn write_data_into(&self, output: &mut [u8]) {
        debug_assert_eq!(output.len(), self.data_len);
        self.asset.write_data(&mut PayloadOutput::buffer(output));
    }

    /// 将编码数据直接写出到负载输出。
    pub(crate) fn emit_data(&self, output: &mut PayloadOutput<'_>) {
        self.asset.write_data(output);
    }

    /// 计算指定 DATA 范围内的 CRC32。
    pub(crate) fn data_crc(&self, range: core::ops::Range<u32>) -> u32 {
        self.asset.data_crc(range)
    }

    /// 返回前三个元数据段（`CODINGS`、可选 `UNIT_GROUPS`、可选 `UNIT_INDEX`）的种类与长度。
    ///
    /// # Panic
    /// 分组表长度计算失败时会因 `expect` 而 panic
    pub(crate) fn sections(&self) -> [Option<(MediaSectionKind, usize)>; 3] {
        [
            Some((MediaSectionKind::CODINGS, self.coding_len)),
            self.has_group_section()
                .then(|| {
                    self.group_len()
                        .map(|len| (MediaSectionKind::UNIT_GROUPS, len))
                })
                .transpose()
                .expect("validated group table size"),
            (self.index_len != 0).then_some((MediaSectionKind::UNIT_INDEX, self.index_len)),
        ]
    }

    /// 写出编码表、分组记录与单元索引的规范序列化内容。
    ///
    /// # Panic
    /// 分组记录未通过先前校验时会在 `expect` 处 panic
    pub(crate) fn emit_metadata(&self, output: &mut PayloadOutput<'_>) {
        output.write(&(self.asset.codings().len() as u32).to_le_bytes());
        let mut params_end = 0;
        for record in self.asset.codings() {
            params_end += record.params().len() as u32;
            output.write(&record.encode_entry(params_end));
        }
        for record in self.asset.codings() {
            output.write(record.params());
        }
        self.visit_group_records(|group| {
            output.write(&group.encode_record().expect("validated group record"));
        })
        .expect("validated group records");
        self.asset.write_indexes(output);
    }
}
