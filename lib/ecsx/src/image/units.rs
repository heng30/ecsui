use core::{iter::FusedIterator, ops::Range};

use super::{AccessCapabilities, Region, RegionError, SurfaceDescriptor, TileGrid, TileGridError};
use crate::ByteAlignment;
use crate::media::{CodingRecord, UnitIndex, UnitIndexError, UnitSelection, UnitSelectionError};

mod decode;
mod output;
mod plan;
mod region;
mod transfer;
mod wire;
pub(crate) use decode::ScalarProfile;
pub use decode::{DecodedUnit, UnitDecodeError, UnitDecodePlan};
pub use plan::{UnitMemoryPlan, UnitPlane, UnitPlanes};
pub(crate) use region::RegionCells;
pub use region::RegionUnits;
pub use wire::EncodedGroupError;
pub(crate) use wire::{GroupSelection, UNIT_GROUP_RECORD_LEN, UnitGroupRecord};

/// 组内包含的平面以及该组区域使用的坐标空间。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupPlanes {
    /// 非零平面位掩码；区域使用逻辑表面坐标。
    Joint(u8),
    /// 单个平面索引；区域使用该平面的元素坐标。
    Plane(u8),
}

impl GroupPlanes {
    /// 返回指定平面索引对应的区域；该平面未被包含时返回 `None`。
    ///
    /// # 参数
    /// - `surface`: 表面描述符，用于把逻辑坐标映射到平面坐标。
    /// - `region`: 组区域。
    /// - `index`: 平面索引。
    ///
    /// # 返回值
    /// 该平面被包含时返回对应区域，否则返回 `None`。
    fn plane_region(self, surface: SurfaceDescriptor, region: Region, index: u8) -> Option<Region> {
        if !self.contains(index) {
            return None;
        }
        match self {
            Self::Joint(_) => region.for_plane(surface, index).ok(),
            Self::Plane(_) => Some(region),
        }
    }

    /// 判断指定平面索引是否包含在组内。
    ///
    /// # 参数
    /// - `index`: 平面索引。
    ///
    /// # 返回值
    /// 包含则返回 `true`；`Joint` 下索引须小于 8 且对应位被置位。
    pub fn contains(self, index: u8) -> bool {
        match self {
            Self::Joint(mask) => index < 8 && mask & (1 << index) != 0,
            Self::Plane(plane) => plane == index,
        }
    }

    /// 返回该组平面坐标空间的宽高。
    ///
    /// # 参数
    /// - `surface`: 表面描述符。
    ///
    /// # 返回值
    /// 成功返回组的宽高。
    ///
    /// # 错误
    /// 平面掩码为空、含无效位或 `Plane` 索引越界时返回 `UnitGroupError::InvalidPlanes`。
    fn dimensions(self, surface: SurfaceDescriptor) -> Result<(u32, u32), UnitGroupError> {
        match self {
            Self::Joint(mask) => {
                let valid = (1u8 << surface.plane_count()) - 1;
                if mask == 0 || mask & !valid != 0 {
                    return Err(UnitGroupError::InvalidPlanes(self));
                }
                Ok((surface.width(), surface.height()))
            }
            Self::Plane(index) => {
                let plane = surface
                    .plane(index)
                    .ok_or(UnitGroupError::InvalidPlanes(self))?;
                Ok((plane.width(), plane.height()))
            }
        }
    }
}

/// 共享参考规则；实际参考状态由帧会话解析。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReferenceMode {
    #[default]
    Independent,
    Previous,
}

/// 一个合成出的解码单元；磁盘上不存储对应的单元结构体。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecodeUnitRef<'a> {
    surface: SurfaceDescriptor,
    region: Region,
    cell: u32,
    planes: GroupPlanes,
    coding: CodingRecord<'a>,
    data: &'a [u8],
    offset: u32,
    reference: ReferenceMode,
    input_alignment: ByteAlignment,
}

impl<'a> DecodeUnitRef<'a> {
    /// 返回该单元对应网格单元的序号。
    pub const fn cell(self) -> u32 {
        self.cell
    }
    /// 按 `planes()` 指定的坐标系返回单元区域（表面坐标或平面坐标）。
    pub const fn region(self) -> Region {
        self.region
    }
    /// 返回该单元所属组的平面配置。
    pub const fn planes(self) -> GroupPlanes {
        self.planes
    }
    /// 返回该单元的编码记录。
    pub const fn coding(self) -> CodingRecord<'a> {
        self.coding
    }
    /// 返回该单元在组 DATA 切片中的编码字节。
    pub const fn data(self) -> &'a [u8] {
        self.data
    }
    /// 相对于所在组 DATA 切片的编码输入范围。
    pub fn data_range(self) -> Range<u32> {
        self.offset..self.offset + self.data.len() as u32
    }
    /// 返回该单元的参考模式。
    pub const fn reference(self) -> ReferenceMode {
        self.reference
    }
    /// 返回该单元声明的输入对齐要求。
    pub const fn input_alignment(self) -> ByteAlignment {
        self.input_alignment
    }
    /// 判断该单元数据指针是否满足声明的输入对齐。
    ///
    /// # 返回值
    /// 指针地址是对齐值的整数倍时返回 `true`。
    pub fn data_address_is_aligned(self) -> bool {
        (self.data.as_ptr() as usize)
            .is_multiple_of(usize::try_from(self.input_alignment.get()).expect("u32 fits usize"))
    }
    /// 返回指定平面在组内的元素坐标区域；未包含该平面时返回 `None`。
    pub fn plane_region(self, index: u8) -> Option<Region> {
        self.planes.plane_region(self.surface, self.region, index)
    }
}

/// 解析所选图像单元的共享规则，无需分配表。
///
/// 构造时只校验几何与输入存储，不校验 profile 语法、校验和、
/// 受支持的加速能力或参考帧的可用性。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitGroup<'a> {
    surface: SurfaceDescriptor,
    grid: TileGrid,
    planes: GroupPlanes,
    coding: CodingRecord<'a>,
    data: &'a [u8],
    selection: UnitSelection<'a>,
    index: UnitIndex<'a>,
    reference: ReferenceMode,
    input_alignment: ByteAlignment,
}

impl<'a> UnitGroup<'a> {
    /// 用表面描述符、编码记录与 DATA 切片创建组构建器。
    ///
    /// # 参数
    /// - `surface`: 表面描述符。
    /// - `coding`: 编码记录，描述组内单元使用的 profile。
    /// - `data`: 组 DATA 切片。
    ///
    /// # 返回值
    /// 返回尚未校验的 `UnitGroupBuilder`。
    pub fn builder(
        surface: SurfaceDescriptor,
        coding: CodingRecord<'a>,
        data: &'a [u8],
    ) -> UnitGroupBuilder<'a> {
        UnitGroupBuilder {
            rules: GroupRules::new(surface, coding),
            data,
        }
    }
    /// 返回表面描述符。
    pub const fn surface(self) -> SurfaceDescriptor {
        self.surface
    }
    /// 返回组使用的瓦片网格。
    pub const fn grid(self) -> TileGrid {
        self.grid
    }
    /// 返回组的平面配置。
    pub const fn planes(self) -> GroupPlanes {
        self.planes
    }
    /// 返回编码记录。
    pub const fn coding(self) -> CodingRecord<'a> {
        self.coding
    }
    /// 返回组的 DATA 切片。
    pub const fn data(self) -> &'a [u8] {
        self.data
    }
    /// 返回单元选择。
    pub const fn selection(self) -> UnitSelection<'a> {
        self.selection
    }
    /// 返回单元索引。
    pub const fn index(self) -> UnitIndex<'a> {
        self.index
    }
    /// 返回参考模式。
    pub const fn reference(self) -> ReferenceMode {
        self.reference
    }
    /// 返回输入对齐要求。
    pub const fn input_alignment(self) -> ByteAlignment {
        self.input_alignment
    }
    /// 返回组内所选单元数量。
    pub const fn len(self) -> usize {
        self.selection.len()
    }
    /// 判断组内是否没有选中单元。
    pub const fn is_empty(self) -> bool {
        self.selection.is_empty()
    }

    /// 报告内置标量 profile 对该组实现了哪些访问能力。
    ///
    /// 不支持的编码标识、修订、参数或采样布局会在宣告能力之前被拒绝。
    pub fn access_capabilities(self) -> Result<AccessCapabilities, UnitDecodeError> {
        ScalarProfile::new(self.coding, self.surface.sample_layout())?;
        Ok(AccessCapabilities::encoded_group(self.grid.len() > 1))
    }

    /// 检查组的实际数据地址是否对齐；各单元相对起始偏移已在构建时检查。
    pub fn data_addresses_are_aligned(self) -> bool {
        self.is_empty()
            || (self.data.as_ptr() as usize).is_multiple_of(
                usize::try_from(self.input_alignment.get()).expect("u32 fits usize"),
            )
    }

    /// 按序数取回第 `ordinal` 个解码单元引用。
    ///
    /// # 参数
    /// - `ordinal`: 单元在选中集合中的序数，从 0 开始。
    ///
    /// # 返回值
    /// 序数有效时返回对应 `DecodeUnitRef`，越界时返回 `None`。
    pub fn get(self, ordinal: usize) -> Option<DecodeUnitRef<'a>> {
        let cell = self.selection.get(ordinal)?;
        let range = self.index.get(ordinal)?;
        Some(DecodeUnitRef {
            surface: self.surface,
            region: self.grid.get(cell as usize)?,
            cell,
            planes: self.planes,
            coding: self.coding,
            data: &self.data[range.start as usize..range.end as usize],
            offset: range.start,
            reference: self.reference,
            input_alignment: self.input_alignment,
        })
    }

    /// 仅当网格单元存在于组的选中集合时返回对应单元引用。
    pub fn cell(self, cell: u32) -> Option<DecodeUnitRef<'a>> {
        self.get(self.selection.position(cell)?)
    }

    /// 从组中提取已校验的 `GroupLayout`，用于后续绑定新的 DATA。
    pub(crate) const fn layout(self) -> GroupLayout<'a> {
        GroupLayout {
            surface: self.surface,
            grid: self.grid,
            planes: self.planes,
            coding: self.coding,
            selection: self.selection,
            index: self.index,
            reference: self.reference,
            input_alignment: self.input_alignment,
        }
    }

    /// 返回按选中顺序遍历单元的双向迭代器。
    pub fn iter(self) -> DecodeUnits<'a> {
        DecodeUnits {
            group: self,
            front: 0,
            back: self.len(),
        }
    }
}

/// 使用借用的编码记录、选择、范围与 DATA 进行组构造，并做校验。
#[derive(Clone, Copy, Debug)]
pub struct UnitGroupBuilder<'a> {
    rules: GroupRules<'a>,
    data: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GroupRules<'a> {
    surface: SurfaceDescriptor,
    coding: CodingRecord<'a>,
    pub(super) tiles: Option<(u32, u32)>,
    pub(super) planes: GroupPlanes,
    pub(super) selection: Option<UnitSelection<'a>>,
    pub(super) index: Option<UnitIndex<'a>>,
    pub(super) reference: ReferenceMode,
    pub(super) input_alignment: ByteAlignment,
}

impl<'a> GroupRules<'a> {
    /// 用默认瓦片、全部平面、默认选择与独立参考模式初始化规则。
    ///
    /// # 参数
    /// - `surface`: 表面描述符。
    /// - `coding`: 编码记录。
    ///
    /// # 返回值
    /// 返回初始化后的规则。
    pub(super) const fn new(surface: SurfaceDescriptor, coding: CodingRecord<'a>) -> Self {
        Self {
            surface,
            coding,
            tiles: None,
            planes: GroupPlanes::Joint((1 << surface.plane_count()) - 1),
            selection: None,
            index: None,
            reference: ReferenceMode::Independent,
            input_alignment: ByteAlignment::ONE,
        }
    }

    /// 根据组平面配置与表面尺寸构造瓦片网格。
    ///
    /// # 返回值
    /// 成功时返回 `TileGrid`。
    ///
    /// # 错误
    /// 平面配置无效或网格构造失败时返回 `UnitGroupError`。
    pub(super) fn grid(&self) -> Result<TileGrid, UnitGroupError> {
        let (width, height) = self.planes.dimensions(self.surface)?;
        let (tile_width, tile_height) = self.tiles.unwrap_or((width.max(1), height.max(1)));
        TileGrid::new(width, height, tile_width, tile_height).map_err(UnitGroupError::Grid)
    }
}

impl<'a> UnitGroupBuilder<'a> {
    /// 设置组的瓦片宽高。
    ///
    /// # 参数
    /// - `width`: 瓦片宽度。
    /// - `height`: 瓦片高度。
    ///
    /// # 返回值
    /// 返回设置后的构建器。
    pub const fn with_tiles(mut self, width: u32, height: u32) -> Self {
        self.rules.tiles = Some((width, height));
        self
    }
    /// 设置组包含的平面配置。
    ///
    /// # 参数
    /// - `planes`: 组的平面配置。
    ///
    /// # 返回值
    /// 返回设置后的构建器。
    pub const fn with_planes(mut self, planes: GroupPlanes) -> Self {
        self.rules.planes = planes;
        self
    }
    /// 设置组的单元选择。
    ///
    /// # 参数
    /// - `selection`: 单元选择。
    ///
    /// # 返回值
    /// 返回设置后的构建器。
    pub const fn with_selection(mut self, selection: UnitSelection<'a>) -> Self {
        self.rules.selection = Some(selection);
        self
    }
    /// 设置组的单元索引。
    ///
    /// # 参数
    /// - `index`: 单元索引。
    ///
    /// # 返回值
    /// 返回设置后的构建器。
    pub const fn with_index(mut self, index: UnitIndex<'a>) -> Self {
        self.rules.index = Some(index);
        self
    }
    /// 设置组的参考模式。
    ///
    /// # 参数
    /// - `reference`: 参考模式。
    ///
    /// # 返回值
    /// 返回设置后的构建器。
    pub const fn with_reference(mut self, reference: ReferenceMode) -> Self {
        self.rules.reference = reference;
        self
    }
    /// 要求每个单元起始偏移按对齐值对齐；实际指针地址的对齐另行检查。
    pub const fn with_input_alignment(mut self, alignment: ByteAlignment) -> Self {
        self.rules.input_alignment = alignment;
        self
    }

    /// 校验规则与 DATA 长度并构造 `UnitGroup`。
    ///
    /// # 返回值
    /// 成功时返回已绑定 DATA 的 `UnitGroup`。
    ///
    /// # 错误
    /// DATA 长度超出 `u32` 或规则校验失败时返回 `UnitGroupError`。
    pub fn build(self) -> Result<UnitGroup<'a>, UnitGroupError> {
        let data_len = u32::try_from(self.data.len()).map_err(|_| UnitGroupError::SizeOverflow)?;
        self.rules.build(data_len)?.bind(self.data)
    }
}

impl<'a> GroupRules<'a> {
    /// 校验几何、选择与索引规则，生成不含 DATA 的 `GroupLayout`。
    ///
    /// # 参数
    /// - `data_len`: DATA 切片的字节长度。
    ///
    /// # 返回值
    /// 成功时返回已校验的 `GroupLayout`。
    ///
    /// # 错误
    /// 网格、选择、索引、单元数量或对齐不符合规则时返回对应的 `UnitGroupError`。
    pub(crate) fn build(self, data_len: u32) -> Result<GroupLayout<'a>, UnitGroupError> {
        let grid = self.grid()?;
        if let (GroupPlanes::Joint(_), Some(first)) = (self.planes, grid.get(0)) {
            for plane in 0..self.surface.plane_count() {
                if self.planes.contains(plane) {
                    first
                        .for_plane(self.surface, plane)
                        .map_err(UnitGroupError::Region)?;
                }
            }
        }
        let selection = match self.selection {
            Some(selection) => selection,
            None => UnitSelection::all(grid.len() as u32).map_err(UnitGroupError::Selection)?,
        };
        if selection.cell_count() as usize != grid.len() {
            return Err(UnitGroupError::CellCountMismatch {
                expected: grid.len(),
                actual: selection.cell_count(),
            });
        }
        let count = selection.len() as u32;
        let index = match self.index {
            Some(index) => index,
            None => {
                let unit_bytes = if count == 0 {
                    if data_len != 0 {
                        return Err(UnitGroupError::UnreferencedData);
                    }
                    0
                } else if count == 1 {
                    data_len
                } else {
                    let average = data_len.div_ceil(count);
                    let step = UnitIndex::aligned(average, self.input_alignment)
                        .map_err(UnitGroupError::Index)?;
                    let prefix = (count - 1)
                        .checked_mul(step)
                        .ok_or(UnitGroupError::SizeOverflow)?;
                    let size = data_len
                        .checked_sub(prefix)
                        .ok_or(UnitGroupError::UnequalFixedUnits)?;
                    let rounded = UnitIndex::aligned(size, self.input_alignment)
                        .map_err(UnitGroupError::Index)?;
                    if rounded != step {
                        return Err(UnitGroupError::UnequalFixedUnits);
                    }
                    size
                };
                UnitIndex::fixed(count, unit_bytes, self.input_alignment)
                    .map_err(UnitGroupError::Index)?
            }
        };
        if index.len() != selection.len() {
            return Err(UnitGroupError::UnitCountMismatch {
                expected: selection.len(),
                actual: index.len(),
            });
        }
        if index.byte_len() != data_len {
            return Err(UnitGroupError::DataLengthMismatch {
                expected: index.byte_len(),
                actual: data_len,
            });
        }
        let mut previous_end = 0;
        for (ordinal, range) in index.iter().enumerate() {
            if range.is_empty() {
                return Err(UnitGroupError::EmptyUnit {
                    ordinal: ordinal as u32,
                });
            }
            if range.start % self.input_alignment.get() != 0 {
                return Err(UnitGroupError::UnalignedUnit {
                    ordinal: ordinal as u32,
                    offset: range.start,
                    alignment: self.input_alignment,
                });
            }
            let expected = UnitIndex::aligned(previous_end, self.input_alignment)
                .map_err(UnitGroupError::Index)?;
            if range.start != expected {
                return Err(UnitGroupError::NonCanonicalUnitStart {
                    ordinal: ordinal as u32,
                    expected,
                    actual: range.start,
                });
            }
            previous_end = range.end;
        }
        Ok(GroupLayout {
            surface: self.surface,
            grid,
            planes: self.planes,
            coding: self.coding,
            selection,
            index,
            reference: self.reference,
            input_alignment: self.input_alignment,
        })
    }
}

/// 已校验的几何与字节范围，与 DATA 是否存在无关。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct GroupLayout<'a> {
    pub(crate) surface: SurfaceDescriptor,
    pub(crate) grid: TileGrid,
    pub(crate) planes: GroupPlanes,
    pub(crate) coding: CodingRecord<'a>,
    pub(crate) selection: UnitSelection<'a>,
    pub(crate) index: UnitIndex<'a>,
    pub(crate) reference: ReferenceMode,
    pub(crate) input_alignment: ByteAlignment,
}

impl<'a> GroupLayout<'a> {
    /// 将第 `ordinal` 个单元与给定数据切片绑定为单元引用。
    ///
    /// # 参数
    /// - `ordinal`: 单元序数。
    /// - `data`: 该单元对应的输入数据。
    ///
    /// # 返回值
    /// 序数越界时返回 `None`；否则返回绑定结果，长度不符时为错误。
    pub(crate) fn bind_unit(
        self,
        ordinal: usize,
        data: &'a [u8],
    ) -> Option<Result<DecodeUnitRef<'a>, UnitGroupError>> {
        let range = self.index.get(ordinal)?;
        let cell = self.selection.get(ordinal)?;
        Some(
            self.check_length(range.end - range.start, data)
                .map(|()| DecodeUnitRef {
                    surface: self.surface,
                    region: self.grid.get(cell as usize).expect("selected cell"),
                    cell,
                    planes: self.planes,
                    coding: self.coding,
                    data,
                    offset: range.start,
                    reference: self.reference,
                    input_alignment: self.input_alignment,
                }),
        )
    }

    /// 将整个布局与 DATA 切片绑定为 `UnitGroup`。
    ///
    /// # 参数
    /// - `data`: 组 DATA 切片。
    ///
    /// # 返回值
    /// 成功时返回已绑定数据的 `UnitGroup`。
    ///
    /// # 错误
    /// 数据长度与索引总长度不一致或超过 `u32` 时返回错误。
    pub(crate) fn bind(self, data: &'a [u8]) -> Result<UnitGroup<'a>, UnitGroupError> {
        self.check_length(self.index.byte_len(), data)?;
        Ok(UnitGroup {
            surface: self.surface,
            grid: self.grid,
            planes: self.planes,
            coding: self.coding,
            data,
            selection: self.selection,
            index: self.index,
            reference: self.reference,
            input_alignment: self.input_alignment,
        })
    }

    /// 校验数据切片长度等于期望的字节数。
    ///
    /// # 参数
    /// - `expected`: 期望的字节长度。
    /// - `data`: 待校验的数据切片。
    ///
    /// # 错误
    /// 长度不一致时返回 `UnitGroupError::DataLengthMismatch`，长度超过 `u32` 时返回 `UnitGroupError::SizeOverflow`。
    fn check_length(self, expected: u32, data: &[u8]) -> Result<(), UnitGroupError> {
        let actual = u32::try_from(data.len()).map_err(|_| UnitGroupError::SizeOverflow)?;
        if expected != actual {
            return Err(UnitGroupError::DataLengthMismatch { expected, actual });
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct DecodeUnits<'a> {
    group: UnitGroup<'a>,
    front: usize,
    back: usize,
}
impl<'a> Iterator for DecodeUnits<'a> {
    type Item = DecodeUnitRef<'a>;
    /// 从前往后取下一个单元引用，耗尽后返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.group.get(index)
    }
    /// 跳过前 `n` 个单元后返回下一个引用；越界时标记耗尽并返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }
    /// 返回剩余单元数量的精确上下界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
    /// 返回剩余单元数量。
    fn count(self) -> usize {
        self.len()
    }
    /// 消耗迭代器并返回最后一个单元引用，空时返回 `None`。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}
impl DoubleEndedIterator for DecodeUnits<'_> {
    /// 从后往前取下一个单元引用，耗尽后返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.group.get(self.back)
    }
    /// 从后往前跳过 `n` 个单元后返回下一个引用；越界时标记耗尽并返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}
impl ExactSizeIterator for DecodeUnits<'_> {
    /// 返回剩余单元数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}
impl FusedIterator for DecodeUnits<'_> {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum UnitGroupError {
    Grid(TileGridError),
    Region(RegionError),
    Selection(UnitSelectionError),
    Index(UnitIndexError),
    InvalidPlanes(GroupPlanes),
    SizeOverflow,
    CellCountMismatch {
        expected: usize,
        actual: u32,
    },
    UnitCountMismatch {
        expected: usize,
        actual: usize,
    },
    DataLengthMismatch {
        expected: u32,
        actual: u32,
    },
    UnequalFixedUnits,
    UnreferencedData,
    EmptyUnit {
        ordinal: u32,
    },
    UnalignedUnit {
        ordinal: u32,
        offset: u32,
        alignment: ByteAlignment,
    },
    NonCanonicalUnitStart {
        ordinal: u32,
        expected: u32,
        actual: u32,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        coding::CodingId,
        image::{ColorDescription, SampleLayout},
        media::{UnitIndexEncoding, UnitSelectionEncoding},
    };

    /// 构造测试用的 5x3 NV12 表面描述符。
    fn surface() -> SurfaceDescriptor {
        SurfaceDescriptor::new(
            5,
            3,
            SampleLayout::NV12,
            ColorDescription::BT709_YUV_LIMITED,
        )
        .unwrap()
    }
    /// 构造测试用的编码记录（`CodingId` `0x1234`，修订 7，参数 `[8, 9]`）。
    fn coding() -> CodingRecord<'static> {
        CodingRecord::new(CodingId::new(0x1234), 7, &[8, 9])
    }

    /// 断言稀疏联合单元共享编码记录、按布局推导色度边界，并正确报告区域与数据范围。
    #[test]
    fn sparse_joint_units_share_coding_and_derive_chroma_edges() {
        let mut selected = [0; 12];
        UnitSelectionEncoding::List
            .encode_into(6, &[0, 2, 5], &mut selected)
            .unwrap();
        let mut ranges = [0; 16];
        UnitIndexEncoding::Offsets
            .encode_into(&[3, 2, 3], crate::ByteAlignment::ONE, &mut ranges)
            .unwrap();
        let data = [1, 2, 3, 4, 5, 6, 7, 8];
        let group = UnitGroup::builder(surface(), coding(), &data)
            .with_tiles(2, 2)
            .with_selection(UnitSelection::list(6, &selected).unwrap())
            .with_index(UnitIndex::offsets(&ranges).unwrap())
            .with_reference(ReferenceMode::Previous)
            .build()
            .unwrap();
        assert_eq!(group.len(), 3);
        assert_eq!(group.grid().len(), 6);
        assert!(group.cell(1).is_none());
        assert_eq!(group.get(2), group.cell(5));
        let edge = group.get(2).unwrap();
        assert_eq!(edge.region(), Region::new(4, 2, 1, 1).unwrap());
        assert_eq!(edge.plane_region(1), Some(Region::new(2, 1, 1, 1).unwrap()));
        assert_eq!(edge.plane_region(2), None);
        assert_eq!(edge.data_range(), 5..8);
        assert_eq!(edge.data(), &[6, 7, 8]);
        assert_eq!(edge.data().as_ptr(), data[5..].as_ptr());
        assert_eq!(edge.coding(), coding());
        assert_eq!(edge.reference(), ReferenceMode::Previous);
        assert!(group.iter().map(|unit| unit.cell()).eq([0, 2, 5]));
        assert_eq!(group.iter().nth_back(1), group.get(1));
        assert_eq!(group.iter().nth(2), group.get(2));
        assert_eq!(group.iter().count(), 3);
        assert_eq!(group.iter().last(), group.get(2));
        let mut exhausted = group.iter();
        assert_eq!(exhausted.nth(usize::MAX), None);
        assert_eq!(exhausted.next_back(), None);
    }

    /// 断言仅被选中的平面约束联合单元边界，而单平面组使用该平面自身网格，同时拒绝无效平面掩码。
    #[test]
    fn only_selected_planes_constrain_joint_boundaries() {
        assert!(matches!(
            UnitGroup::builder(surface(), coding(), &[1; 6])
                .with_tiles(3, 1)
                .build(),
            Err(UnitGroupError::Region(_))
        ));
        let luma = UnitGroup::builder(surface(), coding(), &[1; 6])
            .with_tiles(3, 1)
            .with_planes(GroupPlanes::Joint(1))
            .build()
            .unwrap();
        assert_eq!(luma.len(), 6);
        assert_eq!(
            luma.get(5).unwrap().region(),
            Region::new(3, 2, 2, 1).unwrap()
        );
        assert_eq!(luma.get(5).unwrap().plane_region(1), None);
        let chroma = UnitGroup::builder(surface(), coding(), &[1; 6])
            .with_tiles(1, 1)
            .with_planes(GroupPlanes::Plane(1))
            .build()
            .unwrap();
        assert_eq!((chroma.grid().width(), chroma.grid().height()), (3, 2));
        assert_eq!(
            chroma.get(5).unwrap().region(),
            Region::new(2, 1, 1, 1).unwrap()
        );
        assert_eq!(
            chroma.get(5).unwrap().plane_region(1),
            Some(Region::new(2, 1, 1, 1).unwrap())
        );
        assert_eq!(chroma.get(5).unwrap().plane_region(0), None);
        for planes in [
            GroupPlanes::Joint(0),
            GroupPlanes::Joint(4),
            GroupPlanes::Plane(2),
        ] {
            assert_eq!(
                UnitGroup::builder(surface(), coding(), &[1])
                    .with_planes(planes)
                    .build(),
                Err(UnitGroupError::InvalidPlanes(planes))
            );
        }
    }

    /// 断言省略选择或索引时的默认行为、空组的无歧义范围，以及各类长度与计数不匹配错误。
    #[test]
    fn omitted_maps_and_empty_groups_have_unambiguous_ranges() {
        let whole = UnitGroup::builder(surface(), coding(), &[1, 2, 3])
            .build()
            .unwrap();
        assert_eq!(whole.len(), 1);
        assert_eq!(
            whole.get(0).unwrap().region(),
            Region::new(0, 0, 5, 3).unwrap()
        );
        assert_eq!(whole.get(0).unwrap().data_range(), 0..3);
        assert_eq!(
            whole.get(0).unwrap().reference(),
            ReferenceMode::Independent
        );
        let empty = UnitGroup::builder(surface(), coding(), &[])
            .with_selection(UnitSelection::list(1, &[]).unwrap())
            .build()
            .unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty.get(0), None);
        let empty_surface =
            SurfaceDescriptor::new(0, u32::MAX, SampleLayout::A8, ColorDescription::NONE).unwrap();
        assert!(
            UnitGroup::builder(empty_surface, coding(), &[])
                .build()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            UnitGroup::builder(empty_surface, coding(), &[1]).build(),
            Err(UnitGroupError::UnreferencedData)
        );
        assert_eq!(
            UnitGroup::builder(surface(), coding(), &[]).build(),
            Err(UnitGroupError::EmptyUnit { ordinal: 0 })
        );
        assert!(matches!(
            UnitGroup::builder(surface(), coding(), &[1])
                .with_selection(UnitSelection::all(2).unwrap())
                .build(),
            Err(UnitGroupError::CellCountMismatch { .. })
        ));
        assert!(matches!(
            UnitGroup::builder(surface(), coding(), &[1])
                .with_index(UnitIndex::fixed(2, 1, crate::ByteAlignment::ONE).unwrap())
                .build(),
            Err(UnitGroupError::UnitCountMismatch { .. })
        ));
        assert!(matches!(
            UnitGroup::builder(surface(), coding(), &[1])
                .with_index(UnitIndex::fixed(1, 2, crate::ByteAlignment::ONE).unwrap())
                .build(),
            Err(UnitGroupError::DataLengthMismatch { .. })
        ));
        assert_eq!(
            UnitGroup::builder(surface(), coding(), &[1; 7])
                .with_tiles(2, 2)
                .build(),
            Err(UnitGroupError::UnequalFixedUnits)
        );
    }

    /// 断言偏移对齐不代表输入指针地址对齐，且无法对齐的单元偏移会被拒绝。
    #[test]
    fn aligned_offsets_never_imply_aligned_input_addresses() {
        #[repr(align(64))]
        struct Buffer([u8; 130]);
        let data = Buffer([1; 130]);
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let aligned = UnitGroup::builder(surface, coding(), &data.0[..128])
            .with_tiles(1, 1)
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap();
        assert!(aligned.data_addresses_are_aligned());
        assert!(aligned.iter().all(DecodeUnitRef::data_address_is_aligned));
        let unaligned = UnitGroup::builder(surface, coding(), &data.0[1..129])
            .with_tiles(1, 1)
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap();
        assert!(!unaligned.data_addresses_are_aligned());
        assert!(!unaligned.get(1).unwrap().data_address_is_aligned());
        assert_eq!(unaligned.get(1).unwrap().data_range(), 64..128);
        assert!(matches!(
            UnitGroup::builder(surface, coding(), &data.0[..126])
                .with_tiles(1, 1)
                .with_index(UnitIndex::fixed(2, 63, crate::ByteAlignment::ONE).unwrap())
                .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
                .build(),
            Err(UnitGroupError::UnalignedUnit {
                ordinal: 1,
                offset: 63,
                alignment,
            }) if alignment == 64
        ));
        assert!(crate::ByteAlignment::new(3).is_err());
    }

    /// 断言单元之间的间隙只来自组对齐设置，非规范起始偏移会被拒绝。
    #[test]
    fn group_alignment_is_the_only_source_of_inter_unit_gaps() {
        let surface =
            SurfaceDescriptor::new(2, 1, SampleLayout::A8, ColorDescription::NONE).unwrap();
        let data = [1; 69];
        let index = UnitIndex::fixed(2, 5, crate::ByteAlignment::new(64).unwrap()).unwrap();
        assert!(matches!(
            UnitGroup::builder(surface, coding(), &data)
                .with_tiles(1, 1)
                .with_index(index)
                .build(),
            Err(UnitGroupError::NonCanonicalUnitStart {
                ordinal: 1,
                expected: 5,
                actual: 64
            })
        ));
        let group = UnitGroup::builder(surface, coding(), &data)
            .with_tiles(1, 1)
            .with_index(index)
            .with_input_alignment(crate::ByteAlignment::new(64).unwrap())
            .build()
            .unwrap();
        assert_eq!(group.get(0).unwrap().data_range(), 0..5);
        assert_eq!(group.get(1).unwrap().data_range(), 64..69);
    }
}
