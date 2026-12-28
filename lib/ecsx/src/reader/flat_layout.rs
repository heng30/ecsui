use core::ops::Range;

use super::ReadError;
use crate::ColorFormat;
use crate::header::{FLAT_HEADER_LEN, FlatHeader};
use crate::payload::image::ImageMeta;

/// 经过校验的 FLAT 几何信息与文件相对平面范围，不含像素存储。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlatImageLayout {
    pub(crate) meta: ImageMeta,
    main_end: usize,
    logical_len: usize,
}

impl FlatImageLayout {
    /// 从 FLAT 头部推导并校验布局与各平面范围。
    ///
    /// # 参数
    /// - `header`: 已解析的 FLAT 文件头部
    ///
    /// # 返回值
    /// 校验通过的 FLAT 图像布局。
    ///
    /// # 错误
    /// 颜色格式未知、尺寸或步长溢出、步长小于最小值时返回对应错误。
    pub(super) fn from_header(header: FlatHeader) -> Result<Self, ReadError> {
        let format = ColorFormat::from_u8(header.color_format)
            .ok_or(ReadError::UnknownColorFormat(header.color_format))?;
        let minimum = format
            .minimum_stride(header.width)
            .ok_or(ReadError::SizeOverflow)?;
        if header.stride < minimum {
            return Err(ReadError::StrideTooSmall {
                minimum,
                actual: header.stride,
            });
        }
        let stride = usize::try_from(header.stride).map_err(|_| ReadError::SizeOverflow)?;
        let height = usize::try_from(header.height).map_err(|_| ReadError::SizeOverflow)?;
        let main_len = stride.checked_mul(height).ok_or(ReadError::SizeOverflow)?;
        let extra_len = usize::try_from(
            format
                .extra_size(header.width, header.height, header.stride)
                .ok_or(ReadError::SizeOverflow)?,
        )
        .map_err(|_| ReadError::SizeOverflow)?;
        let main_end = FLAT_HEADER_LEN
            .checked_add(main_len)
            .ok_or(ReadError::SizeOverflow)?;
        let logical_len = main_end
            .checked_add(extra_len)
            .ok_or(ReadError::SizeOverflow)?;
        Ok(Self {
            meta: ImageMeta {
                width: header.width,
                height: header.height,
                stride: header.stride,
                format,
            },
            main_end,
            logical_len,
        })
    }

    /// 返回图像宽度（像素）。
    pub const fn width(self) -> u32 {
        self.meta.width
    }
    /// 返回图像高度（像素）。
    pub const fn height(self) -> u32 {
        self.meta.height
    }
    /// 返回每行字节数（步长）。
    pub const fn stride(self) -> u32 {
        self.meta.stride
    }
    /// 返回像素颜色格式。
    pub const fn format(self) -> ColorFormat {
        self.meta.format
    }
    /// 返回主平面在文件中的字节范围。
    pub fn main_range(self) -> Range<usize> {
        FLAT_HEADER_LEN..self.main_end
    }
    /// 返回附加平面在文件中的字节范围；没有附加平面时返回 `None`。
    pub fn extra_range(self) -> Option<Range<usize>> {
        (self.main_end != self.logical_len).then_some(self.main_end..self.logical_len)
    }
    /// 返回文件逻辑长度（头部加主平面与附加平面）。
    pub const fn logical_len(self) -> usize {
        self.logical_len
    }
}
