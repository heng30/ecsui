#![doc = include_str!("../../docs/glyph-maps.md")]

use core::iter::FusedIterator;

use crate::image::{AtlasMap, Region, TileGrid, TileGridError};

/// 逻辑栅格组织方式，与编码和物理对齐方式无关。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlyphPacking {
    /// 按字形顺序排列的固定单元，无逐字形的映射字节。
    GlyphMajor,
    /// 共享二维表面中显式声明的字形区域。
    Atlas2D,
}

#[derive(Clone, Copy, Debug)]
enum MapSource<'a> {
    Grid(TileGrid),
    Atlas(AtlasMap<'a>),
}

/// 无分配的栅格顺序绑定，适配推导单元或共享图集。
#[derive(Clone, Copy, Debug)]
pub struct GlyphMap<'a> {
    source: MapSource<'a>,
}

impl<'a> GlyphMap<'a> {
    /// 在纵向逻辑表面中推导固定单元区域。
    ///
    /// 单元尺寸必须非零。物理行与单元填充不由本映射描述；它们的地址需要通过存储布局
    /// 才能确定。
    pub fn cells(width: u32, height: u32, count: usize) -> Result<Self, GlyphMapError> {
        let count = u32::try_from(count).map_err(|_| GlyphMapError::SizeOverflow)?;
        let total_height = height
            .checked_mul(count)
            .ok_or(GlyphMapError::SizeOverflow)?;
        let grid =
            TileGrid::new(width, total_height, width, height).map_err(GlyphMapError::Grid)?;
        Ok(Self {
            source: MapSource::Grid(grid),
        })
    }

    /// 用共享图集映射构造字形映射。
    pub const fn atlas(map: AtlasMap<'a>) -> Self {
        Self {
            source: MapSource::Atlas(map),
        }
    }

    /// 返回该映射采用的栅格组织方式。
    pub const fn packing(self) -> GlyphPacking {
        match self.source {
            MapSource::Grid(_) => GlyphPacking::GlyphMajor,
            MapSource::Atlas(_) => GlyphPacking::Atlas2D,
        }
    }

    /// 返回逻辑表面宽度（像素）。
    pub const fn width(self) -> u32 {
        match self.source {
            MapSource::Grid(grid) => grid.width(),
            MapSource::Atlas(map) => map.width(),
        }
    }

    /// 返回逻辑表面高度（像素）。
    pub const fn height(self) -> u32 {
        match self.source {
            MapSource::Grid(grid) => grid.height(),
            MapSource::Atlas(map) => map.height(),
        }
    }

    /// 返回固定单元的 `(宽, 高)`；共享图集映射返回 `None`。
    pub const fn cell_extent(self) -> Option<(u32, u32)> {
        match self.source {
            MapSource::Grid(grid) => Some((grid.tile_width(), grid.tile_height())),
            MapSource::Atlas(_) => None,
        }
    }

    /// 返回底层的图集映射；固定单元映射返回 `None`。
    pub const fn atlas_map(self) -> Option<AtlasMap<'a>> {
        match self.source {
            MapSource::Grid(_) => None,
            MapSource::Atlas(map) => Some(map),
        }
    }

    /// 返回区域数量。
    pub fn len(self) -> usize {
        match self.source {
            MapSource::Grid(grid) => grid.len(),
            MapSource::Atlas(map) => map.len(),
        }
    }

    /// 判断是否没有任何区域。
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// 按字形序号返回区域，越界时返回 `None`。
    pub fn get(self, index: usize) -> Option<Region> {
        match self.source {
            MapSource::Grid(grid) => grid.get(index),
            MapSource::Atlas(map) => map.get(index),
        }
    }

    /// 返回可双端遍历的区域迭代器。
    pub fn iter(self) -> GlyphRegions<'a> {
        GlyphRegions {
            map: self,
            front: 0,
            back: self.len(),
        }
    }
}

impl<'a> IntoIterator for GlyphMap<'a> {
    type Item = Region;
    type IntoIter = GlyphRegions<'a>;

    /// 消耗自身并返回区域迭代器。
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// 精确长度、可双端、支持常数时间跳过的区域迭代器。
#[derive(Clone, Debug)]
pub struct GlyphRegions<'a> {
    map: GlyphMap<'a>,
    front: usize,
    back: usize,
}

impl Iterator for GlyphRegions<'_> {
    type Item = Region;

    /// 从头部取下一个区域，耗尽时返回 `None`。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.map.get(index)
    }

    /// 跳过 `n` 个区域后返回下一个，越界时耗尽迭代器并返回 `None`。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }

    /// 返回剩余区域数的下限与上限，二者相等。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }

    /// 消耗迭代器并返回剩余区域数。
    fn count(self) -> usize {
        self.len()
    }

    /// 消耗迭代器并返回最后一个区域。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}

impl DoubleEndedIterator for GlyphRegions<'_> {
    /// 从尾部取上一个区域，耗尽时返回 `None`。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.map.get(self.back)
    }

    /// 从尾部跳过 `n` 个区域后返回前一个，越界时耗尽迭代器并返回 `None`。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}

impl ExactSizeIterator for GlyphRegions<'_> {
    /// 返回尚未迭代的区域数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}

impl FusedIterator for GlyphRegions<'_> {}

/// 隐式单元几何参数无效。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GlyphMapError {
    SizeOverflow,
    Grid(TileGridError),
}

#[cfg(test)]
mod tests;
