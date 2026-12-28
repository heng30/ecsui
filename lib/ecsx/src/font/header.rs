use crate::{
    types::Fixed,
    wire::{read_u16_le, write_u16_le},
};

/// 字面记录（`FACE` 区段条目）的固定字节长度。
pub(in crate::font) const FACE_RECORD_LEN: usize = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontFace {
    units_per_em: u16,
    default_glyph: super::GlyphId,
    raster_count: u16,
    ascender: Fixed,
    descender: Fixed,
    line_gap: Fixed,
}

impl FontFace {
    /// 构造并校验字体字面记录：`units_per_em` 与 `raster_count` 必须非零。
    ///
    /// # 参数
    /// - `units_per_em`: 每 em 的字体设计单位数，必须大于 0
    /// - `default_glyph`: 缺省字形（`.notdef`）的字形 ID
    /// - `raster_count`: 已栅格化字形数量，必须大于 0
    /// - `ascender`: 上伸部度量，定点数
    /// - `descender`: 下伸部度量，定点数
    /// - `line_gap`: 行间距度量，定点数
    ///
    /// # 返回值
    /// 校验通过时返回 `Ok(FontFace)`。
    ///
    /// # 错误
    /// `units_per_em == 0` 返回 `FontFaceError::ZeroUnitsPerEm`；
    /// `raster_count == 0` 返回 `FontFaceError::ZeroRasterCount`。
    pub const fn new(
        units_per_em: u16,
        default_glyph: super::GlyphId,
        raster_count: u16,
        ascender: Fixed,
        descender: Fixed,
        line_gap: Fixed,
    ) -> Result<Self, FontFaceError> {
        if units_per_em == 0 {
            return Err(FontFaceError::ZeroUnitsPerEm);
        }
        if raster_count == 0 {
            return Err(FontFaceError::ZeroRasterCount);
        }
        Ok(Self {
            units_per_em,
            default_glyph,
            raster_count,
            ascender,
            descender,
            line_gap,
        })
    }

    /// 从小端字节记录解码字面记录，并要求长度恰好等于 `FACE_RECORD_LEN`。
    ///
    /// # 参数
    /// - `bytes`: 字面记录原始字节
    ///
    /// # 错误
    /// 长度不足返回 `Truncated`，多出字节返回 `TrailingBytes`，保留字段非零返回
    /// `ReservedNonZero`，其余校验错误同 `FontFace::new`。
    pub(in crate::font) fn from_record(bytes: &[u8]) -> Result<Self, FontFaceError> {
        if bytes.len() < FACE_RECORD_LEN {
            return Err(FontFaceError::Truncated {
                needed: FACE_RECORD_LEN,
                available: bytes.len(),
            });
        }
        if bytes.len() != FACE_RECORD_LEN {
            return Err(FontFaceError::TrailingBytes {
                byte_len: bytes.len(),
            });
        }
        let units_per_em = read_u16_le(bytes, 0).expect("complete face record");
        if units_per_em == 0 {
            return Err(FontFaceError::ZeroUnitsPerEm);
        }
        let raster_count = read_u16_le(bytes, 4).expect("complete face record");
        if raster_count == 0 {
            return Err(FontFaceError::ZeroRasterCount);
        }
        if read_u16_le(bytes, 6).expect("complete face record") != 0 {
            return Err(FontFaceError::ReservedNonZero);
        }
        Self::new(
            units_per_em,
            super::GlyphId::new(read_u16_le(bytes, 2).expect("complete face record")),
            raster_count,
            Self::fixed(bytes, 8),
            Self::fixed(bytes, 12),
            Self::fixed(bytes, 16),
        )
    }

    /// 按小端格式编码为 `FACE_RECORD_LEN` 字节的记录数组。
    pub(in crate::font) fn encode_record(self) -> [u8; FACE_RECORD_LEN] {
        let mut record = [0; FACE_RECORD_LEN];
        write_u16_le(&mut record, 0, self.units_per_em);
        write_u16_le(&mut record, 2, self.default_glyph.get());
        write_u16_le(&mut record, 4, self.raster_count);
        record[8..12].copy_from_slice(&self.ascender.to_le_bytes());
        record[12..16].copy_from_slice(&self.descender.to_le_bytes());
        record[16..20].copy_from_slice(&self.line_gap.to_le_bytes());
        record
    }

    /// 返回每 em 的设计单位数。
    pub const fn units_per_em(self) -> u16 {
        self.units_per_em
    }

    /// 返回缺省字形的字形 ID。
    pub const fn default_glyph(self) -> super::GlyphId {
        self.default_glyph
    }

    /// 返回已栅格化字形数量。
    pub const fn raster_count(self) -> u16 {
        self.raster_count
    }

    /// 返回上伸部度量（定点数）。
    pub const fn ascender(self) -> Fixed {
        self.ascender
    }

    /// 返回下伸部度量（定点数）。
    pub const fn descender(self) -> Fixed {
        self.descender
    }

    /// 返回行间距度量（定点数）。
    pub const fn line_gap(self) -> Fixed {
        self.line_gap
    }

    /// 从记录中的 4 字节小端字段读取定点数。
    ///
    /// # Panic
    /// `bytes` 必须至少有 `offset + 4` 字节，否则切片会 panic。
    fn fixed(bytes: &[u8], offset: usize) -> Fixed {
        Fixed::from_le_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("complete face record"),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FontFaceError {
    Truncated { needed: usize, available: usize },
    TrailingBytes { byte_len: usize },
    ZeroUnitsPerEm,
    ZeroRasterCount,
    ReservedNonZero,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 构造一份填充了合法值的字面记录测试夹具。
    fn face() -> [u8; FACE_RECORD_LEN] {
        let mut bytes = [0; FACE_RECORD_LEN];
        bytes[0..2].copy_from_slice(&1_000_u16.to_le_bytes());
        bytes[2..4].copy_from_slice(&7_u16.to_le_bytes());
        bytes[4..6].copy_from_slice(&23_u16.to_le_bytes());
        bytes[8..12].copy_from_slice(&800_i32.to_le_bytes());
        bytes[12..16].copy_from_slice(&(-200_i32).to_le_bytes());
        bytes[16..20].copy_from_slice(&100_i32.to_le_bytes());
        bytes
    }

    /// 断言字面记录编解码往返后保留标识、数量与有符号度量。
    #[test]
    fn face_record_preserves_identity_counts_and_signed_metrics() {
        let bytes = face();
        let value = FontFace::from_record(&bytes).unwrap();
        assert_eq!(value.units_per_em(), 1_000);
        assert_eq!(value.default_glyph(), super::super::GlyphId::new(7));
        assert_eq!(value.raster_count(), 23);
        assert_eq!(value.ascender().to_le_bytes(), 800_i32.to_le_bytes());
        assert_eq!(value.descender().to_le_bytes(), (-200_i32).to_le_bytes());
        assert_eq!(value.line_gap().to_le_bytes(), 100_i32.to_le_bytes());

        assert_eq!(value.encode_record(), bytes);
    }

    /// 断言字面记录拒绝截断、尾随字节、零值与保留字段非零。
    #[test]
    fn face_record_rejects_noncanonical_lengths_and_zero_fields() {
        assert!(matches!(
            FontFace::from_record(&face()[..19]),
            Err(FontFaceError::Truncated { .. })
        ));
        let mut trailing = [0; FACE_RECORD_LEN + 1];
        trailing[..FACE_RECORD_LEN].copy_from_slice(&face());
        assert_eq!(
            FontFace::from_record(&trailing),
            Err(FontFaceError::TrailingBytes { byte_len: 21 })
        );
        let mut bytes = face();
        bytes[0..2].fill(0);
        assert_eq!(
            FontFace::from_record(&bytes),
            Err(FontFaceError::ZeroUnitsPerEm)
        );
        let mut bytes = face();
        bytes[4..6].fill(0);
        assert_eq!(
            FontFace::from_record(&bytes),
            Err(FontFaceError::ZeroRasterCount)
        );
        let mut bytes = face();
        bytes[6] = 1;
        assert_eq!(
            FontFace::from_record(&bytes),
            Err(FontFaceError::ReservedNonZero)
        );
    }
}
