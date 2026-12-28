use super::SurfaceDescriptor;
use crate::palette::ColorTableView;

impl SurfaceDescriptor {
    /// 校验并借用可选的原始 RGBA 调色板字节。
    ///
    /// # 参数
    /// - `bytes`: 调色板原始字节；无调色板时为 `None`
    ///
    /// # 返回值
    /// 校验通过时返回 `Some(ColorTableView)` 或表示无调色板的 `None`。
    ///
    /// # 错误
    /// 缺少调色板返回 `Missing`；非索引布局携带调色板返回 `Unexpected`；
    /// 长度不符返回 `SizeMismatch`；长度计算溢出返回 `SizeOverflow`。
    pub(crate) fn read_color_table(
        self,
        bytes: Option<&[u8]>,
    ) -> Result<Option<ColorTableView<'_>>, ColorTableError> {
        self.validate_color_table_size(bytes.map(<[u8]>::len))?;
        Ok(bytes
            .map(|bytes| ColorTableView::from_rgba_bytes(bytes).expect("checked palette length")))
    }

    /// 校验可选的调色板字节大小与采样布局声明的条目数一致。
    ///
    /// # 参数
    /// - `size`: 调色板字节长度；无调色板时为 `None`
    ///
    /// # 返回值
    /// 布局与调色板存在性、长度均匹配时返回 `Ok(())`。
    ///
    /// # 错误
    /// 索引布局缺少调色板返回 `Missing`；非索引布局携带调色板返回
    /// `Unexpected`；长度不匹配返回 `SizeMismatch`；计算长度溢出返回
    /// `SizeOverflow`。
    pub(crate) fn validate_color_table_size(
        self,
        size: Option<usize>,
    ) -> Result<(), ColorTableError> {
        match (self.sample_layout().color_table_entries(), size) {
            (Some(entries), Some(actual)) => {
                let expected = usize::try_from(entries)
                    .ok()
                    .and_then(|entries| entries.checked_mul(4))
                    .ok_or(ColorTableError::SizeOverflow)?;
                if actual != expected {
                    return Err(ColorTableError::SizeMismatch { expected, actual });
                }
                Ok(())
            }
            (Some(_), None) => Err(ColorTableError::Missing),
            (None, Some(_)) => Err(ColorTableError::Unexpected),
            (None, None) => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ColorTableError {
    Missing,
    Unexpected,
    SizeMismatch { expected: usize, actual: usize },
    SizeOverflow,
}
