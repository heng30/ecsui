use core::ops::Range;

use super::{
    EncodedImageError,
    groups::{CodingRecords, GroupMetadata, GroupRecords},
};
use crate::{
    ByteAlignment,
    image::{
        CoverageBudget, DecodeUnitRef, EncodedGroupError, GroupPlanes, Region, RegionError,
        SurfaceDescriptor,
        units::{GroupLayout, RegionCells},
    },
    media::{CodingRecord, CodingTable},
};

#[cfg(test)]
mod tests;

/// 基于分离元数据窗口的编码 IMAGE 寻址视图，不持有 DATA 存储。
///
/// 目录、调色板、元数据校验和以及 DATA 完整性校验仍由调用方负责。组覆盖由 `validate_groups` 在显式工作预算下检查；绑定单元只检查其字节长度，不检查编码语法或校验和。调用方读取该单元的完整输入范围后，再使用现有的 `DecodeUnitRef` API 解码。
///
/// ```
/// use ecsx::{coding::Rle, image::{
///     ColorDescription, CoverageBudget, EncodedImageAsset, EncodedImageView, SampleLayout,
///     SurfaceDescriptor, SurfaceRequirements,
/// }};
/// let surface = SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
/// let payload = EncodedImageAsset::new(surface, Rle::new().record(), &[0x81, 42]).encode().unwrap();
/// let image = EncodedImageView::open(&payload).unwrap().layout();
/// image.validate_groups(&mut CoverageBudget::new(100)).unwrap();
/// let group = image.group(0).unwrap();
/// assert_eq!(group.unit_range(0), Some(0..2));
/// // The caller reads and verifies this range before binding its input.
/// let input = [0x81, 42];
/// let unit = group.unit(0, &input).unwrap();
/// let mut output = [0; 2];
/// unit.decode_plan(SurfaceRequirements::new()).unwrap().decode_into(&mut output).unwrap();
/// assert_eq!(output, [42, 42]);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct EncodedImageLayout<'a> {
    pub(super) metadata: GroupMetadata<'a>,
}

impl<'a> EncodedImageLayout<'a> {
    /// 按声明的 DATA 长度打开编码表、可选的组表与可选的索引区段。`data_file_offset` 为需要检查文件对齐时 DATA 的绝对起始偏移。该函数不会分配、读取或借用任何 DATA 字节。
    ///
    /// # 参数
    /// - `surface`: 声明的 surface 描述符
    /// - `codings`: 编码表区段字节
    /// - `groups`: 可选的组记录表区段字节
    /// - `indexes`: 可选的单元索引区段字节
    /// - `data_len`: 声明的 DATA 区段字节长度
    /// - `data_file_offset`: DATA 在文件中的绝对起始偏移，用于校验文件对齐；`None` 表示不校验
    ///
    /// # 错误
    /// 索引区段为空、存在索引却缺少组表、`data_file_offset + data_len` 溢出或元数据表校验失败时返回对应的 `EncodedImageError`。
    pub fn new(
        surface: SurfaceDescriptor,
        codings: &'a [u8],
        groups: Option<&'a [u8]>,
        indexes: Option<&'a [u8]>,
        data_len: u32,
        data_file_offset: Option<u32>,
    ) -> Result<Self, EncodedImageError> {
        if indexes.is_some_and(|bytes| bytes.is_empty()) {
            return Err(EncodedImageError::EmptyIndexSection);
        }
        if groups.is_none() && indexes.is_some() {
            return Err(EncodedImageError::AmbiguousImplicitGroup);
        }
        if let Some(offset) = data_file_offset {
            offset
                .checked_add(data_len)
                .ok_or(EncodedImageError::SizeOverflow)?;
        }
        let metadata = GroupMetadata {
            surface,
            codings: CodingRecords::Wire(
                CodingTable::open(codings).map_err(EncodedImageError::Codings)?,
            ),
            records: groups.map_or(GroupRecords::Implicit, GroupRecords::Wire),
            indexes: indexes.unwrap_or(&[]),
            data_len,
            file_offset: data_file_offset,
            data_offset: 0,
        };
        metadata.validate_tables()?;
        Ok(Self { metadata })
    }

    /// 用已有的组元数据直接构造布局视图，不额外校验或汇总。
    pub(super) const fn from_metadata(metadata: GroupMetadata<'a>) -> Self {
        Self { metadata }
    }

    /// 返回该布局声明的 surface 描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.metadata.surface
    }
    /// 返回组记录数量。
    pub fn group_count(self) -> usize {
        self.metadata.group_count()
    }

    /// 按与常驻图像相同的规则检查组/索引范围的规范性、文件对齐与精确的静态覆盖。编码支持情况、语法与 DATA 完整性仍需单独检查。
    ///
    /// # 错误
    /// 表结构、组记录、数据范围、索引范围、引用模式或文件对齐不合法，或覆盖不完整、预算不足时返回对应的 `EncodedImageError`。
    pub fn validate_groups(self, budget: &mut CoverageBudget) -> Result<(), EncodedImageError> {
        self.metadata.validate_groups(budget)
    }

    /// 校验表结构后返回所有组输入对齐要求中的最大值。
    ///
    /// # 错误
    /// 表结构校验失败或任一记录非法时返回对应错误。
    pub fn input_alignment(self) -> Result<ByteAlignment, EncodedImageError> {
        self.metadata.input_alignment()
    }

    /// 解析指定下标组的几何信息与字节范围，不读取其编码后的输入。
    ///
    /// # 参数
    /// - `index`: 组下标
    ///
    /// # 错误
    /// 下标越界或组记录无效时返回对应的 `EncodedImageError`。
    pub fn group(self, index: usize) -> Result<ImageGroupLayout<'a>, EncodedImageError> {
        let record = self.metadata.record(index)?;
        let layout = self.metadata.resolve_record(index, record)?.0;
        Ok(ImageGroupLayout {
            index,
            base: record.data_range().start,
            layout,
        })
    }
}

/// 单个已校验组的寻址元数据。借用的单元输入只在解码调用期间绑定。
#[derive(Clone, Copy, Debug)]
pub struct ImageGroupLayout<'a> {
    index: usize,
    base: u32,
    layout: GroupLayout<'a>,
}

impl<'a> ImageGroupLayout<'a> {
    /// 返回该组所属 surface 的描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.layout.surface
    }
    /// 返回该组使用的平面划分。
    pub const fn planes(self) -> GroupPlanes {
        self.layout.planes
    }
    /// 返回该组使用的编码记录。
    pub const fn coding(self) -> CodingRecord<'a> {
        self.layout.coding
    }
    /// 返回该组选中的单元数量。
    pub const fn len(self) -> usize {
        self.layout.selection.len()
    }
    /// 判断该组是否未选中任何单元。
    pub const fn is_empty(self) -> bool {
        self.layout.selection.is_empty()
    }
    /// 返回该组编码输入要求的字节对齐。
    pub const fn input_alignment(self) -> ByteAlignment {
        self.layout.input_alignment
    }

    /// 返回该单元的完整编码输入范围，相对于 DATA 区段，不包含相邻单元与对齐填充。
    ///
    /// # 参数
    /// - `ordinal`: 组内单元序号
    ///
    /// # 返回值
    /// `Some` 为该单元在 DATA 内的字节范围；序号越界时返回 `None`。
    pub fn unit_range(self, ordinal: usize) -> Option<Range<u32>> {
        let range = self.layout.index.get(ordinal)?;
        Some(self.base + range.start..self.base + range.end)
    }

    /// 返回单元矩形：联合组使用 surface 坐标，平面组使用该平面内的元素坐标。
    ///
    /// # 参数
    /// - `ordinal`: 组内单元序号
    ///
    /// # 返回值
    /// `Some` 为该单元的矩形；序号越界时返回 `None`。
    pub fn unit_region(self, ordinal: usize) -> Option<Region> {
        self.layout
            .grid
            .get(self.layout.selection.get(ordinal)? as usize)
    }

    /// 返回与请求的网格空间矩形相交的已存储单元序号。复用稀疏空间选择，不分配内存也不扫描 DATA。
    ///
    /// # 参数
    /// - `region`: 查询矩形
    ///
    /// # 错误
    /// 区域超出该组网格范围时返回 `RegionError`。
    pub fn units_in(self, region: Region) -> Result<impl Iterator<Item = usize> + 'a, RegionError> {
        Ok(
            RegionCells::new(self.layout.grid, self.layout.selection, region)?
                .map(move |cell| self.layout.selection.position(cell).expect("selected cell")),
        )
    }

    /// 将恰好一个单元的输入绑定到现有解码接口。返回的单元同时借用元数据与输入，因此源数据的 I/O 与校验和验证必须在调用前完成。
    ///
    /// ```compile_fail
    /// use ecsx::image::{DecodeUnitRef, ImageGroupLayout};
    /// fn escape<'a>(group: ImageGroupLayout<'a>) -> DecodeUnitRef<'a> {
    ///     let input = [0x81, 42];
    ///     group.unit(0, &input).unwrap()
    /// }
    /// ```
    ///
    /// # 参数
    /// - `ordinal`: 组内单元序号
    /// - `bytes`: 该单元完整的编码输入切片
    ///
    /// # 错误
    /// 序号越界返回 `UnitOutOfBounds`；绑定时字节校验或编码解析失败返回 `Group`。
    pub fn unit(
        self,
        ordinal: usize,
        bytes: &'a [u8],
    ) -> Result<DecodeUnitRef<'a>, EncodedImageError> {
        self.layout
            .bind_unit(ordinal, bytes)
            .ok_or(EncodedImageError::UnitOutOfBounds {
                group: self.index,
                ordinal,
            })?
            .map_err(|error| EncodedImageError::Group {
                index: self.index,
                error: EncodedGroupError::Group(error),
            })
    }
}
