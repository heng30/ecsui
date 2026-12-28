use crate::types::Fixed;

/// 单条字形前进量记录的字节长度（一个 24.8 定点数）。
pub(in crate::font) const ADVANCE_RECORD_LEN: usize = 4;
/// 单条栅格度量记录的字节长度（水平与垂直偏移各 4 字节）。
pub(in crate::font) const RASTER_METRICS_RECORD_LEN: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Advances<'a> {
    bytes: &'a [u8],
}

impl<'a> Advances<'a> {
    /// 校验字节长度是记录长度的整数倍，并把原始字节包装为前进量表视图。
    ///
    /// # 参数
    /// - `bytes`: 待解析的前进量表原始字节，长度须为 `ADVANCE_RECORD_LEN` 的整数倍
    ///
    /// # 错误
    /// 字节长度不是记录长度整数倍时返回 `PlacementError::PartialAdvance`。
    pub fn open(bytes: &'a [u8]) -> Result<Self, PlacementError> {
        if !bytes.len().is_multiple_of(ADVANCE_RECORD_LEN) {
            return Err(PlacementError::PartialAdvance {
                byte_len: bytes.len(),
            });
        }
        Ok(Self { bytes })
    }

    /// 返回前进量表的原始字节切片。
    pub const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 从已按记录长度校验过的字节直接构造视图，不再重复检查。
    pub(in crate::font) const fn from_validated_bytes(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// 返回表中前进量记录的条数。
    pub const fn len(self) -> usize {
        self.bytes.len() / ADVANCE_RECORD_LEN
    }

    /// 判断表中是否没有任何前进量记录。
    pub const fn is_empty(self) -> bool {
        self.bytes.is_empty()
    }

    /// 按序号读取一条前进量（24.8 定点数）。
    ///
    /// # 参数
    /// - `ordinal`: 记录序号，从 0 开始
    ///
    /// # 返回值
    /// 序号在表范围内时返回 `Some(Fixed)`，越界或偏移乘法溢出时返回 `None`。
    pub fn get(self, ordinal: usize) -> Option<Fixed> {
        let offset = ordinal.checked_mul(ADVANCE_RECORD_LEN)?;
        let bytes = self.bytes.get(offset..offset + ADVANCE_RECORD_LEN)?;
        Some(Fixed::from_le_bytes(bytes.try_into().ok()?))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RasterMetrics {
    offset_x: Fixed,
    offset_y: Fixed,
}

impl RasterMetrics {
    /// 用水平与垂直偏移构造一条栅格度量。
    pub const fn new(offset_x: Fixed, offset_y: Fixed) -> Self {
        Self { offset_x, offset_y }
    }

    /// 返回栅格图像的水平偏移量。
    pub const fn offset_x(self) -> Fixed {
        self.offset_x
    }

    /// 返回栅格图像的垂直偏移量。
    pub const fn offset_y(self) -> Fixed {
        self.offset_y
    }

    /// 将度量编码为 8 字节小端记录，水平偏移在前、垂直偏移在后。
    pub(in crate::font) fn encode_record(self) -> [u8; RASTER_METRICS_RECORD_LEN] {
        let mut record = [0; RASTER_METRICS_RECORD_LEN];
        record[..4].copy_from_slice(&self.offset_x.to_le_bytes());
        record[4..].copy_from_slice(&self.offset_y.to_le_bytes());
        record
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RasterMetricsTable<'a> {
    bytes: &'a [u8],
}

impl<'a> RasterMetricsTable<'a> {
    /// 校验字节长度是记录长度的整数倍，并把原始字节包装为栅格度量表视图。
    ///
    /// # 参数
    /// - `bytes`: 待解析的栅格度量表原始字节，长度须为 `RASTER_METRICS_RECORD_LEN` 的整数倍
    ///
    /// # 错误
    /// 字节长度不是记录长度整数倍时返回 `PlacementError::PartialRasterMetrics`。
    pub fn open(bytes: &'a [u8]) -> Result<Self, PlacementError> {
        if !bytes.len().is_multiple_of(RASTER_METRICS_RECORD_LEN) {
            return Err(PlacementError::PartialRasterMetrics {
                byte_len: bytes.len(),
            });
        }
        Ok(Self { bytes })
    }

    /// 返回栅格度量表的原始字节切片。
    pub const fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// 从已按记录长度校验过的字节直接构造视图，不再重复检查。
    pub(in crate::font) const fn from_validated_bytes(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// 返回表中栅格度量记录的条数。
    pub const fn len(self) -> usize {
        self.bytes.len() / RASTER_METRICS_RECORD_LEN
    }

    /// 判断表中是否没有任何栅格度量记录。
    pub const fn is_empty(self) -> bool {
        self.bytes.is_empty()
    }

    /// 按序号读取一条栅格度量。
    ///
    /// # 参数
    /// - `ordinal`: 记录序号，从 0 开始
    ///
    /// # 返回值
    /// 序号在表范围内时返回 `Some(RasterMetrics)`，越界或偏移乘法溢出时返回 `None`。
    pub fn get(self, ordinal: usize) -> Option<RasterMetrics> {
        let offset = ordinal.checked_mul(RASTER_METRICS_RECORD_LEN)?;
        let bytes = self.bytes.get(offset..offset + RASTER_METRICS_RECORD_LEN)?;
        Some(RasterMetrics {
            offset_x: Fixed::from_le_bytes(bytes[..4].try_into().ok()?),
            offset_y: Fixed::from_le_bytes(bytes[4..].try_into().ok()?),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlacementError {
    PartialAdvance { byte_len: usize },
    PartialRasterMetrics { byte_len: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证前进量与栅格偏移能无损往返有符号 24.8 定点数，且记录编码与输入字节一致。
    #[test]
    fn advances_and_raster_offsets_preserve_signed_q24_8_values() {
        let advances = Advances::open(&[0, 1, 0, 0, 0, 254, 255, 255]).unwrap();
        assert_eq!(advances.get(0), Some(Fixed::ONE));
        assert_eq!(
            advances.get(1).unwrap().to_le_bytes(),
            (-512_i32).to_le_bytes()
        );

        let mut bytes = [0; RASTER_METRICS_RECORD_LEN];
        bytes[..4].copy_from_slice(&(-384_i32).to_le_bytes());
        bytes[4..].copy_from_slice(&640_i32.to_le_bytes());
        let metric = RasterMetricsTable::open(&bytes).unwrap().get(0).unwrap();
        assert_eq!(metric.offset_x().to_le_bytes(), (-384_i32).to_le_bytes());
        assert_eq!(metric.offset_y().to_le_bytes(), 640_i32.to_le_bytes());

        assert_eq!(metric.encode_record(), bytes);
    }

    /// 验证不足一条完整记录的字节会被两张表以对应的错误拒绝。
    #[test]
    fn placement_tables_reject_partial_records() {
        assert_eq!(
            Advances::open(&[0; 3]),
            Err(PlacementError::PartialAdvance { byte_len: 3 })
        );
        assert_eq!(
            RasterMetricsTable::open(&[0; 7]),
            Err(PlacementError::PartialRasterMetrics { byte_len: 7 })
        );
    }
}
