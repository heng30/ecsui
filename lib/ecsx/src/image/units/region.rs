use core::iter::FusedIterator;

use super::{DecodeUnitRef, Region, RegionError, TileGrid, UnitGroup};
use crate::media::UnitSelection;

impl<'a> UnitGroup<'a> {
    /// 选中与该组网格空间中某个区域相交的完整单元。
    ///
    /// 联合组使用表面坐标；平面组使用平面元素坐标。查询会检查边界而不裁剪。
    /// 稀疏秩跳会跳过缺失的行与列；不执行单元数组遍历、采样解码或完整性扫描。
    /// 返回的单元可能超出请求的矩形范围。
    ///
    /// ```
    /// use ecsx::{image::{ColorDescription, SampleLayout, SurfaceDescriptor, UnitGroup},
    ///     coding::CodingRecord};
    /// let surface = SurfaceDescriptor::new(8, 2, SampleLayout::A8, ColorDescription::NONE).unwrap();
    /// let group = UnitGroup::builder(surface, CodingRecord::RAW, &[0; 16])
    ///     .with_tiles(2, 1).build().unwrap();
    /// let units = group.units_in(surface.region(3, 0, 2, 2).unwrap()).unwrap();
    /// assert_eq!(units.work_bound(), 9);
    /// assert_eq!(units.map(|unit| unit.cell()).collect::<Vec<_>>(), [1, 2, 5, 6]);
    /// ```
    pub fn units_in(self, region: Region) -> Result<RegionUnits<'a>, RegionError> {
        Ok(RegionUnits {
            group: self,
            cells: RegionCells::new(self.grid(), self.selection(), region)?,
        })
    }
}

/// 按存储顺序排列的借用单元，支持有界的稀疏空间选择。
///
/// 大小提示是上界，不是精确数量。跳过已返回的单元是顺序进行的；
/// 秩跳可避免扫描无关单元和空网格行。
#[derive(Clone, Debug)]
pub struct RegionUnits<'a> {
    group: UnitGroup<'a>,
    cells: RegionCells<'a>,
}

impl RegionUnits<'_> {
    /// 构造后完整遍历时保守的选择探测上界。
    ///
    /// 一次探测执行一次秩/选择范围查找，并可能解析出一个单元。
    /// 每次查找保留索引的有界二分查找/检查点开销。
    /// 此度量不包含语法、校验和、输出与解码。
    /// 该上界不会随迭代器消耗而减小。
    pub const fn work_bound(&self) -> u64 {
        self.cells.work_bound
    }
}

impl<'a> Iterator for RegionUnits<'a> {
    type Item = DecodeUnitRef<'a>;

    /// 返回下一个选中的解码单元。
    ///
    /// # 返回值
    /// 还有相交单元时返回 `Some`，否则返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        self.cells
            .next()
            .map(|cell| self.group.cell(cell).expect("selected grid cell"))
    }

    /// 返回剩余单元数量的上下界提示。
    ///
    /// # 返回值
    /// 下界为 0，上界为当前尚未遍历单元的上界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.cells.size_hint()
    }
}

impl FusedIterator for RegionUnits<'_> {}

#[derive(Clone, Debug)]
pub(crate) struct RegionCells<'a> {
    selection: UnitSelection<'a>,
    columns: u32,
    first_column: u32,
    end_column: u32,
    next_cell: u32,
    end_cell: u32,
    upper: usize,
    work_bound: u64,
    #[cfg(test)]
    probes: u64,
}

impl<'a> RegionCells<'a> {
    /// 在网格与选择集合中创建限定于给定区域的单元游标。
    ///
    /// # 参数
    /// - `grid`: 单元的瓦片网格布局。
    /// - `selection`: 已编码的选择集合。
    /// - `region`: 要查询相交单元的矩形区域。
    ///
    /// # 返回值
    /// 返回用于遍历相交单元索引的 `RegionCells`。
    ///
    /// # 错误
    /// 区域右边界或下边界超出网格范围时返回 `RegionError::OutOfBounds`。
    ///
    /// # Panic
    /// 内部选择范围查询返回 `None` 时 panic。
    pub(crate) fn new(
        grid: TileGrid,
        selection: UnitSelection<'a>,
        region: Region,
    ) -> Result<Self, RegionError> {
        if region.right() > grid.width() || region.bottom() > grid.height() {
            return Err(RegionError::OutOfBounds);
        }
        let mut cells = Self {
            selection,
            columns: grid.columns(),
            first_column: 0,
            end_column: 0,
            next_cell: 0,
            end_cell: 0,
            upper: 0,
            work_bound: 0,
            #[cfg(test)]
            probes: 0,
        };
        if region.is_empty() || selection.is_empty() {
            return Ok(cells);
        }
        cells.first_column = region.x() / grid.tile_width();
        cells.end_column = region.right().div_ceil(grid.tile_width());
        let first_row = region.y() / grid.tile_height();
        let end_row = region.bottom().div_ceil(grid.tile_height());
        cells.next_cell = first_row * cells.columns + cells.first_column;
        cells.end_cell = (end_row - 1) * cells.columns + cells.end_column;
        let enclosing = selection
            .range(cells.next_cell..cells.end_cell)
            .unwrap()
            .len() as u64;
        let rows = u64::from(end_row - first_row);
        let columns = u64::from(cells.end_column - cells.first_column);
        cells.upper = enclosing.min(rows * columns) as usize;
        if cells.upper == 0 {
            cells.next_cell = cells.end_cell;
        } else {
            cells.work_bound = 1 + cells.upper as u64 + 2 * rows.min(enclosing);
        }
        Ok(cells)
    }
}

impl Iterator for RegionCells<'_> {
    type Item = u32;

    /// 返回下一个与查询区域相交的选中网格单元索引。
    ///
    /// # 返回值
    /// 还有相交单元时返回 `Some`，否则返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        while self.next_cell < self.end_cell {
            #[cfg(test)]
            {
                self.probes += 1;
            }
            let Some(cell) = self
                .selection
                .range(self.next_cell..self.end_cell)
                .unwrap()
                .next()
            else {
                self.next_cell = self.end_cell;
                break;
            };
            let row = cell / self.columns;
            let column = cell % self.columns;
            if column < self.first_column {
                self.next_cell = row * self.columns + self.first_column;
            } else if column >= self.end_column {
                let next_row_start =
                    (u64::from(row) + 1) * u64::from(self.columns) + u64::from(self.first_column);
                self.next_cell = next_row_start.min(u64::from(self.end_cell)) as u32;
            } else {
                self.next_cell = cell + 1;
                self.upper -= 1;
                return Some(cell);
            }
        }
        self.upper = 0;
        None
    }

    /// 返回剩余单元数量的上下界提示。
    ///
    /// # 返回值
    /// 下界为 0，上界为剩余可返回单元数的上界。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.upper))
    }
}

impl FusedIterator for RegionCells<'_> {}

#[cfg(test)]
mod tests;
