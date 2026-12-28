#![doc = include_str!("../../docs/atlas-map.md")]

use core::iter::FusedIterator;

use super::{Region, RegionError};
use crate::wire::read_u32_le;

/// 线格式中单个图集区域记录的字节长度。
pub(crate) const ATLAS_REGION_LEN: usize = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Records<'a> {
    Native(&'a [Region]),
    Wire(&'a [u8]),
}

impl Records<'_> {
    /// 返回记录集中区域记录的数量。
    ///
    /// # 返回值
    /// 原生视图返回切片长度，线格式返回字节长度整除记录长度的结果。
    fn len(self) -> usize {
        match self {
            Self::Native(regions) => regions.len(),
            Self::Wire(bytes) => bytes.len() / ATLAS_REGION_LEN,
        }
    }

    /// 读取指定序号记录的 `(x, y, width, height)` 四个字段。
    ///
    /// # 参数
    /// - `index`: 记录序号
    ///
    /// # 返回值
    /// 记录存在时返回四个 `u32` 字段，原生越界或线格式字节不足时返回 `None`。
    fn fields(self, index: usize) -> Option<(u32, u32, u32, u32)> {
        match self {
            Self::Native(regions) => regions
                .get(index)
                .map(|region| (region.x(), region.y(), region.width(), region.height())),
            Self::Wire(bytes) => {
                let offset = index.checked_mul(ATLAS_REGION_LEN)?;
                Some((
                    read_u32_le(bytes, offset)?,
                    read_u32_le(bytes, offset + 4)?,
                    read_u32_le(bytes, offset + 8)?,
                    read_u32_le(bytes, offset + 12)?,
                ))
            }
        }
    }

    /// 将指定序号的记录解析为 `Region`。
    ///
    /// # 参数
    /// - `index`: 记录序号
    ///
    /// # 返回值
    /// 记录不存在时返回 `None`；存在时返回 `Region::new` 的校验结果。
    fn region(self, index: usize) -> Option<Result<Region, RegionError>> {
        let (x, y, width, height) = self.fields(index)?;
        Some(Region::new(x, y, width, height))
    }
}

/// 一个逻辑图集范围内的有序矩形列表。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AtlasMap<'a> {
    width: u32,
    height: u32,
    records: Records<'a>,
}

impl<'a> AtlasMap<'a> {
    /// 借用原生矩形列表并校验整张图集映射。
    pub fn new(width: u32, height: u32, regions: &'a [Region]) -> Result<Self, AtlasMapError> {
        Self::from_source(width, height, Records::Native(regions))
    }

    /// 借用规范的 16 字节小端矩形记录序列。
    pub fn open(width: u32, height: u32, bytes: &'a [u8]) -> Result<Self, AtlasMapError> {
        u32::try_from(bytes.len()).map_err(|_| AtlasMapError::SizeOverflow)?;
        if !bytes.len().is_multiple_of(ATLAS_REGION_LEN) {
            return Err(AtlasMapError::PartialRecord {
                byte_len: bytes.len(),
            });
        }
        Self::from_source(width, height, Records::Wire(bytes))
    }

    /// 校验记录源并构造图集映射。
    ///
    /// # 参数
    /// - `width`: 图集逻辑宽度
    /// - `height`: 图集逻辑高度
    /// - `records`: 原生或线格式记录源
    ///
    /// # 返回值
    /// 校验通过的 `AtlasMap`。
    ///
    /// # 错误
    /// 长度或面积计算溢出返回 `SizeOverflow`；空区域表示不规范返回
    /// `NonCanonicalEmpty`；区域越界或坐标溢出返回 `InvalidRegion`。
    fn from_source(width: u32, height: u32, records: Records<'a>) -> Result<Self, AtlasMapError> {
        let encoded_len = records
            .len()
            .checked_mul(ATLAS_REGION_LEN)
            .ok_or(AtlasMapError::SizeOverflow)?;
        u32::try_from(encoded_len).map_err(|_| AtlasMapError::SizeOverflow)?;
        for index in 0..records.len() {
            let (x, y, region_width, region_height) =
                records.fields(index).expect("valid atlas record index");
            if (region_width == 0 || region_height == 0)
                && (x != 0 || y != 0 || region_width != 0 || region_height != 0)
            {
                return Err(AtlasMapError::NonCanonicalEmpty { index });
            }
            let region = records
                .region(index)
                .expect("valid atlas record index")
                .map_err(|error| AtlasMapError::InvalidRegion { index, error })?;
            if region.right() > width || region.bottom() > height {
                return Err(AtlasMapError::InvalidRegion {
                    index,
                    error: RegionError::OutOfBounds,
                });
            }
        }
        Ok(Self {
            width,
            height,
            records,
        })
    }

    /// 返回图集的逻辑宽度。
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 返回图集的逻辑高度。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 返回区域记录的数量。
    pub fn len(self) -> usize {
        self.records.len()
    }

    /// 判断区域记录是否为空。
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// 返回指定序号的区域。
    ///
    /// # 参数
    /// - `index`: 区域序号
    ///
    /// # 返回值
    /// 序号越界时返回 `None`，否则返回已校验的区域。
    pub fn get(self, index: usize) -> Option<Region> {
        self.records
            .region(index)
            .map(|region| region.expect("validated atlas region"))
    }

    /// 创建双端区域迭代器。
    pub fn iter(self) -> AtlasRegions<'a> {
        AtlasRegions {
            map: self,
            front: 0,
            back: self.len(),
        }
    }
}

impl<'a> IntoIterator for AtlasMap<'a> {
    type Item = Region;
    type IntoIter = AtlasRegions<'a>;

    /// 将图集映射转换为区域迭代器。
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug)]
pub struct AtlasRegions<'a> {
    map: AtlasMap<'a>,
    front: usize,
    back: usize,
}

impl Iterator for AtlasRegions<'_> {
    type Item = Region;

    /// 返回下一个区域并向前推进游标。
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        let index = self.front;
        self.front += 1;
        self.map.get(index)
    }

    /// 跳过 `n` 个区域并返回其后的下一个区域。
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.front += n;
        self.next()
    }

    /// 报告精确的剩余迭代器长度。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }

    /// 返回剩余区域数量，不消耗迭代器。
    fn count(self) -> usize {
        self.len()
    }

    /// 消费迭代器并返回最后一个区域。
    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}

impl DoubleEndedIterator for AtlasRegions<'_> {
    /// 从尾部返回上一个区域并向前收缩游标。
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        self.map.get(self.back)
    }

    /// 从尾部跳过 `n` 个区域并返回其前的区域。
    fn nth_back(&mut self, n: usize) -> Option<Self::Item> {
        if n >= self.len() {
            self.front = self.back;
            return None;
        }
        self.back -= n;
        self.next_back()
    }
}

impl ExactSizeIterator for AtlasRegions<'_> {
    /// 返回尚未访问的区域数量。
    fn len(&self) -> usize {
        self.back - self.front
    }
}

impl FusedIterator for AtlasRegions<'_> {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AtlasMapError {
    SizeOverflow,
    PartialRecord { byte_len: usize },
    InvalidRegion { index: usize, error: RegionError },
    NonCanonicalEmpty { index: usize },
}

#[cfg(test)]
mod tests;
